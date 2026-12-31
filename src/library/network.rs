use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};
mod artwork;
mod epic_preview;
mod steam_prices;
pub(crate) use artwork::{app_url, cached_steam_art, hashed_art, steam_art};
pub(crate) use steam_prices::paid as steam_option_price;
use artwork::{card_image, store_urls};

pub fn image_cache(u: &str) -> Option<PathBuf> {
    let path = load_picture(u, |path, bytes| {
        bytes
            .is_none_or(|buf| {
                image::guess_format(buf).is_ok()
                    || matches!(buf.get(4..12), Some(b"ftypavif" | b"ftypavis"))
            })
            .then(|| path.to_owned())
    })?;
    path.is_file().then_some(path)
}

// Artwork needs a real decode. A cached 200 placeholder or partial JPEG must
// neither shadow a fresh copy forever nor prevent trying the CDN mirror.
pub(crate) fn checked_art<T>(u: &str, decode: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    load_picture(u, |path, bytes| decode_art(path, bytes, &decode))
}

fn decode_art<T>(
    path: &Path,
    bytes: Option<&[u8]>,
    decode: impl FnOnce(&[u8]) -> Option<T>,
) -> Option<T> {
    match bytes {
        Some(buf) if buf.len() <= crate::art::ART_LIMIT => decode(buf),
        Some(_) => None,
        None => decode(&crate::art::local_bytes(path, crate::art::ART_LIMIT)?),
    }
}

#[test]
fn oversized_cached_art_is_replaced_without_decoding_the_old_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("oversized.img");
    fs::File::create(&path)
        .unwrap()
        .set_len(crate::art::ART_LIMIT as u64 + 1)
        .unwrap();
    let check = |file: &Path, bytes: Option<&[u8]>| {
        decode_art(file, bytes, |buf| {
            assert!(buf == b"valid");
            Some(buf.len())
        })
    };
    assert_eq!(
        cached_picture(&path, 79, check, || Some((b"valid".to_vec(), 5))),
        Some(5)
    );
    assert_eq!(
        cached_picture(&path, 79, check, || panic!("duplicate download")),
        Some(5)
    );
}

fn load_picture<T>(u: &str, check: impl Fn(&Path, Option<&[u8]>) -> Option<T>) -> Option<T> {
    let uri = url::Url::parse(u).ok()?;
    if uri.scheme() != "https"
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.port().is_some()
        || !matches!(
            uri.host_str()?,
            "cdn2.unrealengine.com"
                | "cdn1.epicgames.com"
                | "media-cdn.epicgames.com"
                | "avatars.steamstatic.com"
                | "avatars.fastly.steamstatic.com"
                | "avatars.akamai.steamstatic.com"
                | "avatars.cloudflare.steamstatic.com"
                | "shared.fastly.steamstatic.com"
                | "shared.akamai.steamstatic.com"
                | "shared.cloudflare.steamstatic.com"
                | "cdn.akamai.steamstatic.com"
                | "clan.fastly.steamstatic.com"
        )
    {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    u.hash(&mut hasher);
    let id = hasher.finish();
    let path = data_path().join("art").join(format!("{id:x}.img"));
    cached_picture(&path, id, &check, || {
        let path_and_query = &uri[url::Position::BeforePath..url::Position::AfterQuery];
        let load = |host: &str| {
            let buf = native::fetch(host, path_and_query, false)?;
            let value = check(&path, Some(&buf))?;
            Some((buf, value))
        };
        let host = uri.host_str()?;
        let fetch = || {
            load(host).or_else(|| {
                // Mirror only public versioned Steam artwork and hashed avatars. Preserve the path,
                // language and timestamp, and cache under the original identity.
                let fallback = art_mirror(host, uri.path())?;
                load(fallback)
            })
        };
        if uri.path().starts_with("/store_item_assets/steam/apps/") {
            artwork::retry_missing(id, fetch)
        } else {
            fetch()
        }
    })
}

fn cached_picture<T>(
    path: &Path,
    id: u64,
    check: impl Fn(&Path, Option<&[u8]>) -> Option<T>,
    fetch: impl FnOnce() -> Option<(Vec<u8>, T)>,
) -> Option<T> {
    // Hero, thumbnail, ambient and parallax share one in-flight request.
    let request = document_guard(id);
    let _fetch = request.lock().unwrap_or_else(|e| e.into_inner());
    if path.is_file() {
        if let Some(value) = check(path, None) {
            return Some(value);
        }
    }
    let (buf, value) = fetch()?;
    // Already decoded images can still be displayed on a read-only disk.
    if artwork::persist(path, &buf).is_err() && path.exists() {
        // A path-based consumer must not receive the stale invalid file.
        return None;
    }
    Some(value)
}
// A cached avatar is handed to GPUI by path. Do not mark the request done
// on a corrupt file or a response that only has a JPEG signature.
fn valid_avatar(bytes: &[u8]) -> bool {
    if bytes.len() > 1024 * 1024 {
        return false;
    }
    let Ok(mut reader) = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()
    else {
        return false;
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(4 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .is_ok_and(|im| im.width() > 1 && im.height() > 1)
}

pub(crate) fn steam_avatar_cache(url: &str) -> Option<PathBuf> {
    let path = load_picture(url, |path, bytes| {
        let valid = match bytes {
            Some(buf) => valid_avatar(buf),
            None => {
                if fs::metadata(path).ok()?.len() > 1024 * 1024 {
                    return None;
                }
                valid_avatar(&fs::read(path).ok()?)
            }
        };
        valid.then(|| path.to_owned())
    })?;
    path.is_file().then_some(path)
}

#[test]
fn steam_avatar_rejects_broken_files_and_tracking_pixels() {
    let image = |size| {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(size, size)
            .write_to(&mut out, image::ImageFormat::Jpeg)
            .unwrap();
        out.into_inner()
    };
    let avatar = image(64);
    assert!(valid_avatar(&avatar));
    assert!(!valid_avatar(&avatar[..20]));
    assert!(!valid_avatar(&image(1)));
    assert!(!valid_avatar(&image(513)));
}

fn art_mirror(host: &str, path: &str) -> Option<&'static str> {
    if let Some(path) = path.strip_prefix('/').and_then(|s| s.strip_suffix(".jpg")) {
        let hash = path
            .strip_suffix("_medium")
            .or_else(|| path.strip_suffix("_full"))
            .unwrap_or(path);
        if hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return match host {
                "avatars.steamstatic.com" => Some("avatars.akamai.steamstatic.com"),
                "avatars.fastly.steamstatic.com"
                | "avatars.akamai.steamstatic.com"
                | "avatars.cloudflare.steamstatic.com" => Some("avatars.steamstatic.com"),
                _ => None,
            };
        }
    }
    let relative = path.strip_prefix("/store_item_assets/steam/apps/")?;
    let (app, rest) = relative.split_once('/')?;
    if app.parse::<u32>().ok()? == 0 || !rest.contains('/') {
        return None;
    }
    match host {
        "shared.fastly.steamstatic.com" => Some("shared.akamai.steamstatic.com"),
        "shared.cloudflare.steamstatic.com" | "shared.akamai.steamstatic.com" => {
            Some("shared.fastly.steamstatic.com")
        }
        _ => None,
    }
}

#[test]
fn mirror_only_hashed_steam_avatars() {
    let host = "avatars.fastly.steamstatic.com";
    let hash = "ab".repeat(20);
    for suffix in ["", "_medium", "_full"] {
        let path = format!("/{hash}{suffix}.jpg");
        assert_eq!(art_mirror(host, &path), Some("avatars.steamstatic.com"));
        assert!(art_mirror("cdn1.epicgames.com", &path).is_none());
    }
    for path in [
        "/avatar.jpg",
        &format!("/other/{hash}.jpg"),
        &format!("/{hash}_extra.jpg"),
    ] {
        assert!(art_mirror(host, path).is_none());
    }
}

#[test]
fn mirror_only_versioned_store_art() {
    let host = "shared.fastly.steamstatic.com";
    let p = "/store_item_assets/steam/apps/2/hash/header_2x.jpg";
    assert_eq!(art_mirror(host, p), Some("shared.akamai.steamstatic.com"));
    assert!(art_mirror("cdn1.epicgames.com", p).is_none());
    assert!(art_mirror(host, "/store_item_assets/steam/apps/2/logo.png").is_none());
    assert!(art_mirror(host, "/profiles/55/avatar.jpg").is_none());
    assert!(art_mirror(host, "/store_item_assets/steam/apps/abc/123/name.jpg").is_none());
}

static STORE_SINCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn invalidate_store() {
    STORE_SINCE.store(now(), std::sync::atomic::Ordering::Relaxed);
}
// Only immutable-ish catalog fields receive the longer TTL. Prices, offers,
// availability and news keep their shorter regional refresh and invalidation.
fn catalog_ttl(host: &str, path: &str) -> u64 {
    match host {
        "store-site-backend-static.ak.epicgames.com"
            if path.starts_with("/freeGamesPromotions?") =>
        {
            300
        }
        "store.steampowered.com"
            if path.starts_with(
                "/search/results/?query&start=0&count=30&category1=998&specials=1&maxprice=free&",
            ) =>
        {
            300
        }
        "api.steampowered.com"
            if path.starts_with("/IStoreService/GetTagList/")
                || path.starts_with("/IPlayerService/GetGameAchievements/") =>
        {
            3 * 86400
        }
        "api.steamcmd.net" if path.starts_with("/v1/info/") => 86400,
        "store.steampowered.com" if path.starts_with("/recommended/morelike/app/") => 86400,
        "store.steampowered.com"
            if path.starts_with("/api/appdetails?")
                && path.ends_with("&filters=basic,categories") =>
        {
            86400
        }
        "store-content.ak.epicgames.com"
            if path.starts_with("/api/") && path.contains("/content/products/") =>
        {
            86400
        }
        _ => 7200,
    }
}

// One request per uncached regional document. The map only contains active
// requests, so loading a long storefront does not retain every parsed response.
fn document_guard(id: u64) -> std::sync::Arc<std::sync::Mutex<()>> {
    use std::sync::{Arc, Mutex, OnceLock, Weak};
    type Requests = std::collections::HashMap<u64, Weak<Mutex<()>>>;
    static LOCKS: OnceLock<Mutex<Requests>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(lock) = locks.get(&id).and_then(Weak::upgrade) {
        return lock;
    }
    locks.retain(|_, lock| lock.strong_count() > 0);
    let lock = Arc::new(Mutex::new(()));
    locks.insert(id, Arc::downgrade(&lock));
    lock
}

#[test]
fn storefront_cache_separates_metadata_from_volatile_offers() {
    assert_eq!(
        catalog_ttl(
            "api.steampowered.com",
            "/IStoreService/GetTagList/v1/?language=russian"
        ),
        259200
    );
    assert_eq!(
        catalog_ttl(
            "store.steampowered.com",
            "/api/appdetails?appids=7&filters=basic,categories"
        ),
        86400
    );
    for path in [
        "/api/appdetails?appids=7",
        "/api/appdetails?appids=7&filters=basic,categories,price_overview",
        "/search/results/?start=1",
    ] {
        assert_eq!(catalog_ttl("store.steampowered.com", path), 7200);
    }
    let one = document_guard(17);
    assert!(std::sync::Arc::ptr_eq(&one, &document_guard(17)));
    assert!(!std::sync::Arc::ptr_eq(&one, &document_guard(18)));
}

// GraphQL can time out on one offer and still return the other hundreds.
// Trust only a path to an explicit null offer in a module we actually read.
// A missing key, a failed price field or a wider error invalidates the reply.
fn missing_epic_offer(data: &Value, error: &Value) -> Option<()> {
    if text(&error["message"]).trim().is_empty()
        || error
            .get("status")
            .is_some_and(|status| status.as_u64() != Some(200))
    {
        return None;
    }
    let path = error.get("path")?.as_array()?;
    let [store, layout, rest @ ..] = path.as_slice() else {
        return None;
    };
    if store != "Storefront" || layout != "storefrontModulesPaginated" {
        return None;
    }
    let mut node = &data["data"]["Storefront"]["storefrontModulesPaginated"];
    let mut tail = rest;
    for _ in 0..2 {
        let [modules, index, next @ ..] = tail else {
            return None;
        };
        if modules != "modules" {
            return None;
        }
        node = node
            .get("modules")?
            .get(usize::try_from(index.as_u64()?).ok()?)?;
        tail = next;
        if let [offers, row, offer] = tail {
            if offers != "offers" || offer != "offer" {
                return None;
            }
            let entry = node
                .get("offers")?
                .get(usize::try_from(row.as_u64()?).ok()?)?;
            return entry.get("offer")?.is_null().then_some(());
        }
    }
    None
}

// A carousel or an announcement can survive a failed regional offer query.
// Do not let it replace a populated layout or memoize two hours of misses.
pub(crate) fn epic_layout_currency<'a>(data: &'a Value, country: &str) -> Option<&'a str> {
    if data.get("error").is_some() {
        return None;
    }
    if let Some(errors) = data.get("errors") {
        let errors = errors.as_array()?;
        if errors.is_empty() || errors.iter().any(|e| missing_epic_offer(data, e).is_none()) {
            return None;
        }
    }
    // A cross-region editorial tile can carry a different currency. Determine
    // the market from actual priced offers, not empty sections or banners.
    let mut currencies = HashMap::<&str, usize>::new();
    for module in modules(data) {
        for row in module["offers"].as_array().into_iter().flatten() {
            let total = &row["offer"]["price"]["totalPrice"];
            let code = text(&total["currencyCode"]);
            if code.len() == 3
                && code.bytes().all(|c| c.is_ascii_uppercase())
                && total["discountPrice"].as_u64().is_some()
                && total["originalPrice"].as_u64().is_some()
            {
                *currencies.entry(code).or_default() += 1;
            }
        }
    }
    let (currency, _) = currencies.into_iter().max_by_key(|&(code, n)| (n, code))?;
    match country {
        "US" | "us" if currency != "USD" => None,
        "UA" | "ua" if currency != "UAH" => None,
        _ => Some(currency),
    }
}

pub(crate) fn epic_layout_usable(data: &Value, country: &str) -> bool {
    epic_layout_currency(data, country).is_some()
}

fn cacheable_document(host: &str, path: &str, data: &Value) -> bool {
    if data.get("errors").is_some() || data.get("error").is_some() {
        return false;
    }
    let populated = |v: &Value| v.as_array().is_some_and(|rows| !rows.is_empty());
    match host {
        "store.steampowered.com" if path.starts_with("/recommended/morelike/app/") => {
            data.as_array().is_some_and(|ids| {
                (1..=14).contains(&ids.len())
                    && ids.iter().all(|id| {
                        id.as_u64()
                            .is_some_and(|v| (1..u32::MAX as u64).contains(&v))
                    })
            })
        }
        "store-site-backend-static.ak.epicgames.com" if path.starts_with("/storefrontLayout?") => {
            let country = path
                .split(['?', '&'])
                .find_map(|p| p.strip_prefix("country="))
                .unwrap_or_default();
            epic_layout_usable(data, country)
        }
        "api.steampowered.com" if path.starts_with("/IStoreBrowseService/GetItems/") => {
            populated(&data["response"]["store_items"])
        }
        "store.steampowered.com" if path.starts_with("/api/featuredcategories/") => {
            ["specials", "new_releases", "top_sellers", "coming_soon"]
                .iter()
                .any(|&s| populated(&data[s]["items"]))
        }
        "store.steampowered.com" if path.starts_with("/api/appdetails?") => {
            data.as_object().is_some_and(|rows| {
                !rows.is_empty()
                    && rows.values().all(|row| {
                        row["success"] == true
                            && row["data"].as_object().is_some_and(|obj| !obj.is_empty())
                    })
            })
        }
        "store-site-backend-static.ak.epicgames.com"
            if path.starts_with("/freeGamesPromotions?") =>
        {
            data["data"]["Catalog"]["searchStore"]["elements"].is_array()
        }
        "store.steampowered.com"
            if path.starts_with("/api/storesearch/") || path.starts_with("/search/results/") =>
        {
            data["items"].is_array()
        }
        "api.steampowered.com" if path.starts_with("/IStoreQueryService/Query/") => {
            let response = &data["response"];
            response["metadata"]["count"] == 0 || populated(&response["store_items"])
        }
        "store.steampowered.com" if path.starts_with("/events/ajaxgetpartnereventspageable/") => {
            data["success"] == 1 && data["events"].as_array().is_some_and(|v| !v.is_empty())
        }
        "api.steampowered.com" if path.starts_with("/ISteamNews/") => data["appnews"]["newsitems"]
            .as_array()
            .is_some_and(|v| !v.is_empty()),
        "store-content.ak.epicgames.com" if path == "/api/ru/content/blog" => {
            data.as_array().is_some_and(|v| !v.is_empty())
        }
        "store-content.ak.epicgames.com" if path.starts_with("/api/") => {
            if let Some((_, slug)) = path.split_once("/content/products/") {
                crate::epic_product::product_document(data, slug)
            } else {
                data.as_object().is_some_and(|o| !o.is_empty())
            }
        }
        _ => data.as_object().is_some_and(|o| !o.is_empty()),
    }
}

#[test]
fn incomplete_catalog_pages_do_not_poison_a_retry() {
    let valid = |data: Value| {
        cacheable_document(
            "api.steampowered.com",
            "/IStoreQueryService/Query/v1/?input_json=example",
            &data,
        )
    };
    assert!(!valid(serde_json::json!({"response":{}})));
    assert!(!valid(serde_json::json!({"response":{"store_items":[]}})));
    assert!(valid(
        serde_json::json!({"response":{"metadata":{"count":0}}})
    ));
    assert!(valid(
        serde_json::json!({"response":{"store_items":[{"appid":7}]}})
    ));
}

#[test]
fn incomplete_store_replies_are_not_kept_for_hours() {
    use serde_json::json;
    let more = |ids| {
        cacheable_document(
            "store.steampowered.com",
            "/recommended/morelike/app/21/",
            &ids,
        )
    };
    assert!(more(json!([3, 5, 7])));
    assert!(!more(json!([])));
    assert!(!more(json!([0])));
    assert!(!more(json!([u32::MAX])));
    assert!(!more(json!(["name"])));
    let product = |data| {
        cacheable_document(
            "store-content.ak.epicgames.com",
            "/api/ru/content/products/orbit",
            &data,
        )
    };
    assert!(product(json!({"_slug":"orbit","pages":[{"type":"productHome"}]})));
    assert!(product(json!({"data":{"navTitle":"Orbit"}})));
    assert!(!product(json!({"_slug":"other","pages":[{"type":"productHome"}]})));
    assert!(!product(json!({"message":"busy","data":{}})));
    for (host, path, ok) in [
        (
            "store-site-backend-static.ak.epicgames.com",
            "/storefrontLayout?locale=ru",
            json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
                {"id":"sale","modules":[{"offers":[{"offer":{"price":{"totalPrice":{
                    "currencyCode":"USD","discountPrice":0,"originalPrice":100
                }}}}]}]}
            ]}}}}),
        ),
        (
            "api.steampowered.com",
            "/IStoreBrowseService/GetItems/v1/",
            json!({"response":{"store_items":[{"appid":6}]}}),
        ),
        (
            "store.steampowered.com",
            "/api/featuredcategories/?cc=ua",
            json!({"top_sellers":{"items":[{"id":6}]}}),
        ),
        (
            "store.steampowered.com",
            "/api/appdetails?appids=6",
            json!({"6":{"success":true,"data":{"name":"Sample"}}}),
        ),
    ] {
        assert!(cacheable_document(host, path, &ok));
        for fail in [
            json!({}),
            json!({"error":"busy"}),
            json!({"6":{"success":false}}),
            json!({"response":{"store_items":[]}}),
            json!({"data":null}),
        ] {
            assert!(!cacheable_document(host, path, &fail));
        }
    }
}

// Cache only anonymous, regional storefront documents, never account or profile data.
pub(crate) fn storefront_get(host: &str, path: &str) -> Option<Value> {
    storefront_cached(host, path, || native::fetch(host, path, false))
}

// The recommendation endpoint returns HTML. Persist only the validated IDs
// from the released-games grid, never an entire page or a failed response.
pub(crate) fn similar_ids(app: u32, cc: &str, parse: impl FnOnce(&str) -> Vec<u32>) -> Vec<u32> {
    let host = "store.steampowered.com";
    let path = format!("/recommended/morelike/app/{app}/?cc={cc}&l=russian");
    storefront_cached(host, &path, || {
        let html = native::fetch_progress(host, &path, false, Some(96 * 1024), |_| {})?;
        let ids = parse(&String::from_utf8_lossy(&html));
        serde_json::to_vec(&ids).ok()
    })
    .and_then(|v| serde_json::from_value(v).ok())
    .unwrap_or_default()
}

fn document_key(host: &str, path: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    (host, path).hash(&mut hash);
    hash.finish()
}

fn document_stamp(file: &Path) -> Option<u64> {
    file.metadata()
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|t| t.as_secs())
}

fn document_fresh(host: &str, path: &str, stamp: u64, at: u64) -> bool {
    let ttl = catalog_ttl(host, path);
    at.checked_sub(stamp).is_some_and(|age| age < ttl)
        && (ttl > 7200 || stamp > STORE_SINCE.load(std::sync::atomic::Ordering::Relaxed))
}

fn read_document(file: &Path, host: &str, path: &str) -> Option<Value> {
    if file.metadata().ok()?.len() > 12 * 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&fs::read(file).ok()?)
        .ok()
        .filter(|data| cacheable_document(host, path, data))
}

fn storefront_cached(
    host: &str,
    path: &str,
    fetch: impl FnOnce() -> Option<Vec<u8>>,
) -> Option<Value> {
    let key = document_key(host, path);
    let request = document_guard(key);
    let _guard = request.lock().unwrap_or_else(|e| e.into_inner());
    let dir = data_path().join("store-v2");
    let file = dir.join(format!("{key:x}.json"));
    if document_stamp(&file).is_some_and(|stamp| document_fresh(host, path, stamp, now())) {
        if let Some(cached) = read_document(&file, host, path) {
            return Some(cached);
        }
    }
    #[cfg(test)]
    let requested = std::time::Instant::now();
    let bytes = fetch()?;
    #[cfg(test)]
    let network_time = requested.elapsed();
    let data: Value = serde_json::from_slice(&bytes).ok()?;
    if cacheable_document(host, path, &data) {
        use std::io::Write;
        if fs::create_dir_all(&dir).is_ok() {
            if let Ok(mut temp) = tempfile::NamedTempFile::new_in(&dir) {
                if temp.write_all(&bytes).is_ok() {
                    let _ = temp.persist(file);
                }
            }
        }
    } else if host == "api.steampowered.com" && path.starts_with("/IStoreQueryService/Query/") {
        // An empty array without a confirmed count is a failed page, not EOF.
        return None;
    }
    #[cfg(test)]
    if bytes.len() > 200_000 {
        println!(
            "Public catalog {host} {} KiB, network {:?}, total {:?}",
            bytes.len() / 1024,
            network_time,
            requested.elapsed()
        );
    }
    Some(data)
}
fn one_line(input: &str) -> String {
    let mut tag = false;
    let clean: String = input
        .chars()
        .filter_map(|ch| match ch {
            '<' => {
                tag = true;
                Some(' ')
            }
            '>' => {
                tag = false;
                Some(' ')
            }
            _ if tag => None,
            _ => Some(ch),
        })
        .collect();
    clean
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn hardware(item: &Value) -> bool {
    // StoreBrowse can identify a physical purchase even for a newly released
    // device. Featured categories often supply only the title.
    if let Some(shipping) = item["best_purchase_option"]["requires_shipping"].as_bool() {
        return shipping;
    }
    let key = crate::model::normalize(text(&item["name"]));
    [
        "steamdeck",
        "steamframe",
        "steammachine",
        "steamcontroller",
        "valveindex",
        "steamlinkhardware",
    ]
    .iter()
    .any(|p| key.starts_with(p))
}
fn get(host: &str, path: &str, auth: bool) -> Option<Value> {
    serde_json::from_slice(&native::fetch(host, path, auth)?).ok()
}
fn api(path: &str) -> Option<Value> {
    get("api.steampowered.com", path, true)
}
pub fn friends(user: u64) -> Option<Vec<Contact>> {
    if user == 0 {
        return None;
    }
    let result = api(&format!(
        "/ISteamUser/GetFriendList/v1/?steamid={user}&relationship=friend"
    ))?;
    let ids: Vec<String> = result["friendslist"]["friends"]
        .as_array()?
        .iter()
        .filter_map(|f| {
            text(&f["steamid"])
                .parse::<u64>()
                .ok()
                .map(|n| n.to_string())
        })
        .collect();
    let mut users = vec![];
    for group in ids.chunks(100) {
        let response = api(&format!(
            "/ISteamUser/GetPlayerSummaries/v2/?steamids={}",
            group.join(",")
        ))?;
        for p in response["response"]["players"].as_array()? {
            if let Some(person) = steam_player(p) {
                users.push(person);
            }
        }
    }
    users.sort_by_cached_key(|f| {
        (
            !f.playing(),
            !f.availability.online(),
            f.name.to_lowercase(),
        )
    });
    Some(users)
}
fn steam_player(p: &Value) -> Option<Contact> {
    use Availability::*;
    let id = text(&p["steamid"]).parse::<u64>().ok()?;
    let name = text(&p["personaname"]).trim();
    if id == 0 || name.is_empty() {
        return None;
    }
    let mut availability = match p["personastate"].as_u64() {
        Some(0) if matches!(p["communityvisibilitystate"].as_u64(), Some(1 | 2)) => Private,
        Some(0) => Offline,
        Some(1) => Online,
        Some(2) => Busy,
        Some(3) => Away,
        Some(4) => Snooze,
        Some(5) => LookingToTrade,
        Some(6) => LookingToPlay,
        _ => Unknown,
    };
    let game = text(&p["gameextrainfo"]).trim();
    let app = text(&p["gameid"]).parse().unwrap_or_default();
    if (!game.is_empty() || app != 0) && !availability.online() {
        availability = Online;
    }
    let mut detail = String::new();
    if availability == Offline {
        if let Some(last) = p["lastlogoff"].as_u64().filter(|&t| t > 0 && t <= now()) {
            detail = format!("Последний выход · {}", age(last));
        }
    }
    let photo_url = ["avatarmedium", "avatarfull", "avatar"]
        .into_iter()
        .map(|k| text(&p[k]))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    Some(Contact {
        last_played: Default::default(),
        played: Default::default(),
        id,
        name: name.into(),
        game: game.into(),
        app,
        avatar: String::new(),
        availability,
        linked_steam: None,
        photo_url: photo_url.into(),
        detail,
        minutes: 0,
        store: Store::Steam,
    })
}

// Only the public profile of a locally known Steam contact. No cookies or account tokens.
fn read_public_profile(person: &mut Contact, data: &[u8]) -> Option<()> {
    let source = std::str::from_utf8(data).ok()?;
    let doc = roxmltree::Document::parse_with_options(
        source,
        roxmltree::ParsingOptions {
            nodes_limit: 24000,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    let field = |key: &str| {
        root.children()
            .find(|n| n.has_tag_name(key))
            .and_then(|n| n.text())
            .unwrap_or_default()
            .trim()
    };
    if !root.has_tag_name("profile") || field("steamID64").parse::<u64>().ok()? != person.id {
        return None;
    }
    if !field("avatarMedium").is_empty() {
        person.photo_url = field("avatarMedium").into();
    }
    if !field("steamID").is_empty() {
        person.name = field("steamID").into();
    }
    if matches!(
        field("privacyState"),
        "private" | "friendsonly" | "friendsOnly"
    ) {
        person.played.clear();
        person.last_played.clear();
        person.availability = Availability::Private;
        return Some(());
    }
    for game in root
        .descendants()
        .filter(|n| n.has_tag_name("mostPlayedGame"))
    {
        let value = |key: &str| {
            game.children()
                .find(|r| r.has_tag_name(key))
                .and_then(|r| r.text())
                .unwrap_or_default()
                .trim()
        };
        if let Some(app) = value("gameLink")
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .and_then(|id| id.parse::<u32>().ok())
            .filter(|id| *id != 0)
        {
            let minutes = value("hoursOnRecord")
                .replace(',', "")
                .parse::<f32>()
                .map(|h| (h * 60.).round() as u32)
                .unwrap_or_default();
            person.played.insert(format!("steam:{app}"), minutes);
            if value("hoursPlayed")
                .replace(',', ".")
                .parse::<f32>()
                .is_ok_and(|v| v > 0.)
            {
                person
                    .last_played
                    .entry(format!("steam:{app}"))
                    .or_insert(now().saturating_sub(14 * 86400));
            }
        }
    }
    let state = field("onlineState");
    let message = field("stateMessage");
    person.availability = match state {
        "offline" => Availability::Offline,
        "in-game" | "ingame" | "online" => match message {
            "Busy" | "Do Not Disturb" => Availability::Busy,
            "Away" => Availability::Away,
            "Snooze" => Availability::Snooze,
            _ => Availability::Online,
        },
        _ => Availability::Unknown,
    };
    if person.availability.online() {
        if let Some(info) = root.children().find(|n| n.has_tag_name("inGameInfo")) {
            for node in info.children().filter(|n| n.is_element()) {
                let value = node.text().unwrap_or_default().trim();
                match node.tag_name().name() {
                    "gameName" => person.game = value.into(),
                    "gameLink" => {
                        person.app = value
                            .split("/app/")
                            .nth(1)
                            .and_then(|p| p.split('/').next()?.parse().ok())
                            .unwrap_or_default()
                    }
                    _ => {}
                }
            }
        }
        if person.game.is_empty() && matches!(state, "in-game" | "ingame") {
            if let Some((_, name)) = message.split_once("<br") {
                if let Some((_, line)) = name.split_once('>') {
                    person.game = line.split('<').next().unwrap_or_default().trim().to_owned();
                }
            }
        }
    }
    Some(())
}

#[derive(Default)]
pub struct PublicProfile {
    pub member: String,
    pub top: Vec<(u32, String)>,
}
pub fn public_profile(id: u64) -> PublicProfile {
    let mut info = PublicProfile::default();
    let Some(data) = native::fetch(
        "steamcommunity.com",
        &format!("/profiles/{id}/?xml=1"),
        false,
    ) else {
        return info;
    };
    let Ok(xml) = std::str::from_utf8(&data) else {
        return info;
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 24000,
            ..Default::default()
        },
    ) else {
        return info;
    };
    let profile = doc.root_element();
    let value = |key: &str| {
        profile
            .children()
            .find(|e| e.has_tag_name(key))
            .and_then(|e| e.text())
            .unwrap_or_default()
    };
    if value("steamID64").parse::<u64>().ok() != Some(id) || value("privacyState") != "public" {
        return info;
    }
    info.member = value("memberSince").to_owned();
    for row in profile
        .descendants()
        .filter(|n| n.has_tag_name("mostPlayedGame"))
        .take(3)
    {
        let field = |key: &str| {
            row.children()
                .find(|e| e.has_tag_name(key))
                .and_then(|e| e.text())
                .unwrap_or_default()
        };
        if let (Ok(app), name) = (
            field("gameLink")
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("")
                .parse(),
            field("gameName"),
        ) {
            if !name.is_empty() {
                info.top.push((app, name.to_owned()));
            }
        }
    }
    info
}

fn refresh_presence(person: &mut Contact) {
    person.remember_game();
    person.clear_presence();
    if person.store == Store::Steam && person.id > 76561197960265728 {
        if let Some(data) = native::fetch(
            "steamcommunity.com",
            &format!("/profiles/{}/?xml=1", person.id),
            false,
        ) {
            let _ = read_public_profile(person, &data);
        }
    }
}
#[cfg(test)]
pub fn public_contact(mut person: Contact) -> Contact {
    let previous = person.photo_url.clone();
    refresh_presence(&mut person);
    cache_photo(&mut person, &previous);
    person
}

// A bounded stream avoids blocking GPUI's image/animation workers.
pub fn contact_updates(
    mut people: Vec<Contact>,
    public: bool,
    history: bool,
) -> async_channel::Receiver<Contact> {
    use std::{
        sync::{Arc, Mutex},
        thread,
        time::{Duration, Instant},
    };
    let (tx, rx) = async_channel::bounded(12);
    people.sort_by_key(|p| (p.playing(), p.availability.online(), p.avatar.is_empty()));
    let count = people.len().min(4);
    let queue = Arc::new(Mutex::new(people));
    for n in 0..count {
        let tx = tx.clone();
        let queue = queue.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(n as u64 * 90));
            while !tx.is_closed() {
                let Some(mut f) = queue.lock().unwrap().pop() else {
                    break;
                };
                let start = Instant::now();
                let before = f.avatar.clone();
                let old = if public {
                    f.photo_url.clone()
                } else {
                    String::new()
                };
                if public {
                    refresh_presence(&mut f);
                    if tx.send_blocking(f.clone()).is_err() {
                        break;
                    }
                }
                if public || before.is_empty() {
                    cache_photo(&mut f, &old);
                }
                if f.avatar != before && tx.send_blocking(f.clone()).is_err() {
                    break;
                }
                if history && !public && f.availability != Availability::Private && !tx.is_closed()
                {
                    if let Some(v)=api(&format!("/IPlayerService/GetOwnedGames/v1/?steamid={}&include_played_free_games=true",f.id)){
                        for row in v["response"]["games"].as_array().into_iter().flatten(){
                            if let (Some(id),Some(minutes))=(row["appid"].as_u64(),row["playtime_forever"].as_u64().filter(|&t|t>0)){
                                f.played.insert(format!("steam:{id}"),minutes.min(u32::MAX as u64) as u32);
if let Some(at)=row["rtime_last_played"].as_u64(){f.last_played.insert(format!("steam:{id}"),at);}
                            }
                        }
                        if tx.send_blocking(f).is_err(){break;}
                    }
                }
                if public || history {
                    thread::sleep(Duration::from_millis(400).saturating_sub(start.elapsed()));
                }
            }
        });
    }
    rx
}

pub fn cache_photo(person: &mut Contact, previous: &str) {
    if person.photo_url.is_empty() {
        return;
    }
    if !person.avatar.is_empty()
        && person.photo_url.rsplit('/').next() == previous.rsplit('/').next()
    {
        return;
    }
    if let Some(path) = steam_avatar_cache(&person.photo_url) {
        person.avatar = path.to_string_lossy().into_owned();
    }
}

fn app_id(row: &Value) -> Option<u32> {
    let id = u32::try_from(row["appid"].as_u64()?).ok()?;
    is_steam_game_id(id).then_some(id)
}

#[test]
fn steam_game_rows_never_truncate_or_import_runtime_ids() {
    use serde_json::json;
    for bad in [0, u64::from(COMMON_REDISTRIBUTABLES), u64::from(u32::MAX), (1 << 32) + 42] {
        assert_eq!(app_id(&json!({"appid":bad})), None);
    }
    assert_eq!(app_id(&json!({"appid":42})), Some(42));
}

pub fn owned(r: &mut Report) {
    if r.user == 0 {
        return;
    }
    let Some(v)=api(&format!("/IPlayerService/GetOwnedGames/v1/?steamid={}&include_appinfo=true&include_played_free_games=true",r.user))else{return};
    for row in v["response"]["games"].as_array().into_iter().flatten() {
        let Some(id) = app_id(row) else {
            continue;
        };
        let title = text(&row["name"]);
        if title.is_empty() {
            continue;
        }
        art::remember_steam_icon(id, text(&row["img_icon_url"]));
        let i = index(&mut r.games, id, title, Store::Steam, format!("steam:{id}"));
        let g = &mut r.games[i];
        attach(
            g,
            Launch {
                target: Target::Steam(id),
                dir: PathBuf::new(),
                bytes: 0,
            },
        );
        g.time = g
            .time
            .max(row["playtime_forever"].as_u64().unwrap_or(0).min(u64::from(u32::MAX)) as u32);
        if let Some(mins) = row["playtime_2weeks"].as_u64() {
            g.recent = mins.min(u64::from(u32::MAX)) as u32
        }
        g.stamp = g
            .stamp
            .max(row["rtime_last_played"].as_u64().unwrap_or_default());
        if g.key == "custom" {
            super::steam::artwork(&native::steam_folder(), id, g);
        }
    }
}
mod collections;
mod events;
pub(crate) use events::{game_news, latest_news};

#[derive(Clone)]
pub struct Story {
    pub(crate) featured: Option<events::Announcement>,
    pub timestamp: u64,
    pub title: String,
    pub link: String,
    pub date: String,
    pub image: Option<PathBuf>,
}
#[derive(Default)]
pub struct GameInfo {
    pub description: String,
    pub genres: String,
    pub studio: String,
    pub released: String,
}

pub fn game_info(id: u32, region: Region) -> GameInfo {
    let cc = region.steam();
    let url=format!("/api/appdetails?appids={id}&cc={cc}&l=russian&filters=basic,developers,genres,release_date");
    let Some(value) = storefront_get("store.steampowered.com", &url) else {
        return GameInfo::default();
    };
    let d = &value[id.to_string()]["data"];
    GameInfo {
        description: one_line(text(&d["short_description"])),
        genres: d["genres"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| g["description"].as_str())
            .take(3)
            .collect::<Vec<_>>()
            .join("  ·  "),
        studio: text(&d["developers"][0]).into(),
        released: text(&d["release_date"]["date"]).into(),
    }
}
pub fn epic_news() -> Vec<Story> {
    let Some(data) = storefront_get("store-content.ak.epicgames.com", "/api/ru/content/blog")
    else {
        return vec![];
    };
    data.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let slug = text(&row["slug"]);
            if slug.is_empty() || !slug.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
                return None;
            }
            let timestamp = text(&row["date"])
                .parse::<jiff::Timestamp>()
                .ok()?
                .as_second()
                .max(0) as u64;
            if timestamp > now() {
                return None;
            }
            Some(Story {
                featured: None,
                timestamp,
                link: format!("https://store.epicgames.com/ru/news/{slug}"),
                date: age(timestamp),
                title: one_line(text(&row["title"])),
                image: None,
            })
        })
        .collect()
}
#[cfg(any(test, feature = "previews"))]
pub fn news(id: u32) -> Vec<Story> {
    events::load(id, None)
}
#[derive(Clone)]
pub struct Offer {
    pub tags: Vec<u32>,
    pub intro: String,
    pub poster: Option<&'static str>,
    pub epic: bool,
    pub id: u32,
    pub name: String,
    pub cost: String,
    pub sale: u32,
    pub cover: &'static str,
}
#[derive(Clone)]
pub struct FreeGame {
    pub epic_items: Vec<String>,
    pub steam: u32,
    pub ends: u64,
    pub title: String,
    pub url: String,
    pub image: Option<PathBuf>,
}
// Steam supplies minor units and an ISO code or, for StoreBrowse,
// just a formatted price to identify the currency. Never convert a foreign offer.
pub(crate) fn steam_amount(
    cc: &str,
    amount: &Value,
    currency: &str,
    label: &str,
) -> Option<String> {
    let label = label.trim();
    let cents = amount.as_u64().or_else(|| amount.as_str()?.parse().ok());
    // Coming-soon and temporarily unpriced titles also have a zero amount.
    // Only an explicit free flag should become a free label.
    if cents == Some(0) {
        return None;
    }
    let market_currency = match cc.to_ascii_lowercase().as_str() {
        "us" => Some("USD"),
        "ca" => Some("CAD"),
        "ru" => Some("RUB"),
        "gb" => Some("GBP"),
        "kz" => Some("KZT"),
        "pl" => Some("PLN"),
        "jp" => Some("JPY"),
        "br" => Some("BRL"),
        "in" => Some("INR"),
        "au" => Some("AUD"),
        "de" | "fr" | "nl" | "it" | "es" | "at" | "fi" | "pt" | "be" | "ie" => Some("EUR"),
        _ => None,
    };
    if !currency.is_empty()
        && market_currency.is_some_and(|expected| !currency.eq_ignore_ascii_case(expected))
    {
        return None;
    }
    if !label.is_empty() && matches!(market_currency, Some("USD" | "EUR")) {
        let marker = label.trim_matches(|c: char| {
            c.is_ascii_digit() || c.is_whitespace() || matches!(c, '.' | ',' | '\'' | '-')
        });
        match market_currency {
            Some("USD") if !matches!(marker, "$" | "US$" | "USD") => return None,
            Some("EUR") if !matches!(marker, "€" | "EUR") => return None,
            _ => {}
        }
    }
    if cc.eq_ignore_ascii_case("ua") {
        let uah_label = label.contains('₴') || label.contains("UAH") || label.contains("грн");
        let is_uah = if currency.is_empty() {
            uah_label
        } else {
            currency.eq_ignore_ascii_case("UAH") && (label.is_empty() || uah_label)
        };
        if !is_uah {
            return None;
        }
        let n = cents?;
        return Some(if n % 100 == 0 {
            format!("{} ₴", n / 100)
        } else {
            format!("{},{:02} ₴", n / 100, n % 100)
        });
    }
    if !label.is_empty() {
        return Some(label.to_owned());
    }
    let n = cents?;
    (!currency.is_empty()).then(|| format!("{}.{:02} {}", n / 100, n % 100, currency))
}

pub(crate) fn package_price(cc: &str, option: &Value) -> Option<String> {
    steam_amount(
        cc,
        &option["final_price_in_cents"],
        steam_prices::currency(cc, option),
        text(&option["formatted_final_price"]),
    )
}

#[test]
fn steam_prices_keep_minor_units_and_reject_another_market() {
    use serde_json::json;
    assert_eq!(
        steam_amount("ua", &json!(41900), "UAH", "").as_deref(),
        Some("419 ₴")
    );
    assert_eq!(
        steam_amount("ua", &json!(87960), "UAH", "879,60₴").as_deref(),
        Some("879,60 ₴")
    );
    assert_eq!(
        package_price(
            "ua",
            &json!({"final_price_in_cents":"41900","formatted_final_price":"419,00₴"})
        )
        .as_deref(),
        Some("419 ₴")
    );
    assert_eq!(steam_amount("ua", &json!(0), "UAH", ""), None);
    assert_eq!(steam_amount("ua", &json!(1999), "EUR", ""), None);
    assert_eq!(steam_amount("ua", &json!(1999), "", "19,99 €"), None);
    assert_eq!(steam_amount("ua", &json!(1999), "UAH", "19,99 €"), None);
    assert_eq!(steam_amount("us", &json!(1999), "", "19,99 €"), None);
    assert_eq!(steam_amount("de", &json!(1999), "EUR", "$19.99"), None);
    assert_eq!(
        steam_amount("nl", &json!(1999), "EUR", "19,99 €").as_deref(),
        Some("19,99 €")
    );
}

pub fn price(app: u32, region: Region) -> Option<String> {
    if !is_steam_game_id(app) {
        return None;
    }
    let cc = region.steam();
    let result = get(
        "store.steampowered.com",
        &format!("/api/appdetails?appids={app}&cc={cc}&l=russian&filters=price_overview"),
        false,
    )?;
    let data = &result[app.to_string()]["data"];
    let info = &data["price_overview"];
    let cost = steam_amount(
        cc,
        &info["final"],
        text(&info["currency"]),
        text(&info["final_formatted"]),
    )?;
    let sale = info["discount_percent"].as_u64().unwrap_or_default();
    if sale >= 100 || !crate::product::paid_label(&cost) {
        return None;
    }
    Some(if sale > 0 {
        format!("-{sale}%   ·   {cost}")
    } else {
        cost
    })
}
/// Only the foreground accounts can personalize a storefront. Secondary
/// libraries are considered later when removing games the user already owns.
#[derive(Default)]
pub(crate) struct DiscoveryRequest {
    pub steam: Option<(u64, dash_cm::discovery::Discovery)>,
    pub epic: Vec<crate::epic_recommendations::Seed>,
}
impl DiscoveryRequest {
    // Runs on a catalog worker in parallel with the public, anonymous feeds.
    fn steam_ids(&self) -> Vec<u32> {
        let Some((owner, session)) = &self.steam else {
            return Vec::new();
        };
        let Some(runtime) = crate::accounts::service() else {
            return Vec::new();
        };
        runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(4), session.list(*owner))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default()
        })
    }
}

#[derive(Default, Clone)]
pub struct Storefront {
    pub steam_ranks: HashMap<u32, usize>,
    // Chart positions are independent of personalized recommendations. Use
    // the same normalized Epic keys as epic_sections, even on mixed pages.
    pub played: HashMap<u32, usize>,
    pub epic_played: HashMap<String, usize>,
    pub free_rank: HashMap<u32, usize>,
    pub epic_free_rank: HashMap<String, usize>,
    pub steam_original: HashMap<u32, String>,
    pub epic_original: HashMap<String, String>,
    pub catalog_start: usize,
    pub recommended: Vec<Offer>,
    pub epic_reasons: HashMap<String, crate::epic_recommendations::Reason>,
    pub extra: Vec<Offer>,
    pub offers: Vec<Offer>,
    pub new: Vec<Offer>,
    pub popular: HashMap<u32, usize>,
    pub sale: Vec<Offer>,
    pub best: Vec<Offer>,
    pub coming: Vec<Offer>,
    pub affinity: HashMap<u32, i32>,
    pub chart: Vec<Ranked>,
    /// Original launch dates from regional offers, independent of the major-release chart.
    pub release_dates: HashMap<u32, u64>,
    pub region: Region,
    pub epic: Vec<FreeGame>,
    pub gifts: Vec<Offer>,
    pub gift_terms: HashMap<u32, crate::free_license::Offer>,
    pub upcoming: Option<(u64, Option<PathBuf>)>,
    // The Epic feed includes regular-priced entries. The index stays stable
    // across tabs, so a detail action always resolves to the same product.
    pub epic_sales: Vec<EpicSale>,
    pub epic_sections: HashMap<String, [Option<usize>; 3]>,
    pub epic_prices: HashMap<String, EpicPrice>,
    // Browsable cached covers, or a partial upstream response. Keep retrying
    // until the market supplies a complete catalog.
    pub epic_incomplete: bool,
    // Earliest change in either store, including the next Epic reveal.
    pub next_offer_change: Option<u64>,
    pub offers_changed: bool,
    pub events: Vec<(String, String)>,
    pub seasonal: bool,
    pub event_art: Option<&'static str>,
    pub complete: bool,
}
#[derive(Clone, Default)]
pub struct EpicPrice {
    pub title: String,
    pub slug: String,
    pub label: String,
    pub ends: Option<u64>,
}
impl EpicPrice {
    pub fn current(&self, title: &str, slug: &str, at: u64) -> Option<&str> {
        if self.ends.is_some_and(|end| at >= end) {
            return None;
        }
        let slug = crate::epic_product::page_key(slug);
        if !slug.is_empty() && !self.slug.is_empty() {
            if !crate::epic_product::page_key(&self.slug).eq_ignore_ascii_case(slug) {
                return None;
            }
        } else if self.title.trim().to_lowercase() != title.trim().to_lowercase() {
            return None;
        }
        Some(&self.label)
    }
}

#[derive(Clone)]
pub struct EpicSale {
    pub epic_items: Vec<String>,
    pub offer: Offer,
    pub slug: String,
    pub steam: Option<u32>,
    pub rank: usize,
    pub score: i32,
}

// Editorial modules can localize the same offer differently. Keep the
// original rank and prefer an alias linked to Steam so the combined feed
// can still use its AppID. Editions can share a page or a base item.
fn collapse_epic_aliases(rows: Vec<EpicSale>) -> Vec<EpicSale> {
    let mut positions = HashMap::<_, usize>::new();
    let mut out: Vec<EpicSale> = Vec::with_capacity(rows.len());
    for mut row in rows {
        let slug = crate::epic_product::page_key(&row.slug);
        if !slug.is_empty() && !row.epic_items.is_empty() {
            // epic_items returns a sorted, unique list of namespace:item keys.
            let key = (slug.to_ascii_lowercase(), row.epic_items.clone());
            if let Some(&i) = positions.get(&key) {
                if row.steam.is_some() && out[i].steam.is_none() {
                    row.rank = out[i].rank;
                    row.offer.id = i as u32;
                    out[i] = row;
                }
                continue;
            }
            positions.insert(key, out.len());
        }
        row.offer.id = out.len() as u32;
        out.push(row);
    }
    out
}

// An offer's own id belongs to the checkout service. Only catalog item
// references can be compared with the namespace:item:artifact asset keys.
pub(crate) fn epic_items(offer: &Value) -> Vec<String> {
    let mut keys = Vec::new();
    let mut add = |item: &Value, id: &str| {
        let namespace = item["namespace"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| text(&offer["namespace"]));
        if [namespace, id].iter().all(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }) {
            keys.push(format!("{namespace}:{id}"));
        }
    };
    add(offer, text(&offer["catalogItemId"]));
    for item in offer["items"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&offer["catalogItem"]))
    {
        add(
            item,
            item["catalogItemId"]
                .as_str()
                .unwrap_or_else(|| text(&item["id"])),
        );
    }
    keys.sort_unstable();
    keys.dedup();
    keys
}

pub(crate) fn epic_base_game(item: &Value) -> bool {
    item["offerType"] == "BASE_GAME"
        || (item["offerType"] == "OTHERS"
            && item["categories"].as_array().is_some_and(|categories| {
                categories
                    .iter()
                    .any(|entry| entry["path"] == "games/edition/base")
            }))
}

// Epic sends null when no restriction is defined. Validate every entry
// even if a matching country already appeared earlier in the list.
fn region_permits(list: &Value, country: &str, allow_list: bool) -> bool {
    if list.is_null() {
        return true;
    }
    let Some(codes) = list.as_array() else {
        return false;
    };
    let mut matched = false;
    for value in codes {
        let Some(code) = value
            .as_str()
            .filter(|s| s.len() == 2 && s.bytes().all(|c| c.is_ascii_alphabetic()))
        else {
            return false;
        };
        matched |= code.eq_ignore_ascii_case(country);
    }
    codes.is_empty() || matched == allow_list
}

pub(crate) fn epic_region_allowed(offer: &Value, country: &str) -> bool {
    region_permits(&offer["countriesBlacklist"], country, false)
        && region_permits(&offer["countriesWhitelist"], country, true)
}

pub(crate) fn epic_preorder(item: &Value) -> bool {
    let future = item["pcReleaseDate"]
        .as_str()
        .or_else(|| item["releaseDate"].as_str())
        .and_then(|d| d.parse::<jiff::Timestamp>().ok())
        .is_some_and(|date| date.as_second() > now() as i64);
    item["prePurchase"] == true || future
}

// Use Steam's tag vocabulary in the UI. Raw Epic ids overlap (e.g. 1210
// is an Epic shooter) and language, platform or accessibility features are
// not genre preferences. Keep unknown ids separate for Epic-only ranking.
pub(crate) fn epic_genres(item: &Value) -> Vec<u32> {
    let mut genres = vec![];
    for tag in item["tags"].as_array().into_iter().flatten() {
        let Some(id) = text(&tag["id"])
            .parse::<u32>()
            .ok()
            .or_else(|| u32::try_from(tag["id"].as_u64()?).ok())
        else {
            continue;
        };
        let mapped: &[u32] = match id {
            1216 => &[19],
            1336 => &[19, 21],
            1117 => &[21],
            1210 => &[1774],
            1294 => &[3839],
            1218 => &[1667],
            1307 => &[1695],
            1298 => &[3964],
            1212 => &[699],
            1367 => &[122],
            1393 => &[599],
            1283 => &[701],
            1287 => &[1684],
            1080 => &[1662],
            1263 => &[492],
            1115 => &[9],
            1370 => &[4182],
            1296 => &[597],
            1344 => &[1743],
            1181 => &[1666],
            // Do not turn common storefront metadata into preference signals.
            9547 | 10719 | 39070 | 39071 | 9549 | 1371 | 20000.. => continue,
            _ => {
                genres.push(id | 1 << 31);
                continue;
            }
        };
        genres.extend_from_slice(mapped);
    }
    genres.sort_unstable();
    genres.dedup();
    genres
}
fn epic_image<'a>(item: &'a Value, kind: &str) -> Option<&'a str> {
    item["keyImages"]
        .as_array()?
        .iter()
        .filter(|img| img["type"] == kind)
        .filter_map(|img| img["url"].as_str())
        .find(|url| {
            url.starts_with("https://cdn1.epicgames.com/")
                || url.starts_with("https://cdn2.unrealengine.com/")
                || url.starts_with("https://media-cdn.epicgames.com/")
        })
}
fn epic_icon(item: &Value) -> Option<&str> {
    art::EPIC_ICON_TYPES
        .iter()
        .find_map(|kind| epic_image(item, kind))
}
fn epic_wide(item: &Value) -> impl Iterator<Item = &str> {
    [
        "OfferImageWide",
        "DieselStoreFrontWide",
        "DieselGameBox",
        "Featured",
        "Thumbnail",
    ]
    .into_iter()
    .filter_map(move |kind| epic_image(item, kind))
}
fn epic_poster(item: &Value) -> Option<&str> {
    ["OfferImageTall", "DieselGameBoxTall"]
        .into_iter()
        .find_map(|kind| epic_image(item, kind))
}
pub(crate) fn modules(root: &Value) -> Vec<&Value> {
    let mut list = vec![];
    for m in root["data"]["Storefront"]["storefrontModulesPaginated"]["modules"]
        .as_array()
        .into_iter()
        .flatten()
    {
        list.push(m);
        list.extend(m["modules"].as_array().into_iter().flatten());
    }
    list
}
fn campaign_link(src: &str) -> Option<String> {
    if !src.starts_with("/browse?")
        && !src.starts_with("/sales-and-specials/")
        && !src.starts_with("/sale/")
    {
        return None;
    }
    let link = url::Url::parse(&format!("https://store.epicgames.com{src}")).ok()?;
    if link.host_str() != Some("store.epicgames.com") || link.path().contains("..") {
        return None;
    }
    Some(format!(
        "https://store.epicgames.com/ru{}",
        &link[url::Position::BeforePath..]
    ))
}
impl Storefront {
    fn epic_promos(&mut self, data: &Value, interests: &HashMap<String, i32>) {
        let Some(currency) = epic_layout_currency(data, self.region.epic()) else {
            return;
        };
        self.epic_incomplete = data.get("errors").is_some();
        let mut sections = modules(data);
        for m in &sections {
            let title = text(&m["title"]).trim();
            if (title.to_lowercase().contains("распродаж") || text(&m["id"]).contains("-sale"))
                && !matches!(
                    text(&m["id"]),
                    "games-on-sale" | "module-content/breaker-sales-and-specials"
                )
                && !title.is_empty()
                && title.len() <= 210
            {
                if let Some(uri) = campaign_link(text(&m["link"]["src"])) {
                    if !self.events.iter().any(|e| e.1 == uri) {
                        if self.events.is_empty() {
                            if let Some(pic) = m["image"]["src"].as_str().filter(|v| {
                                v.starts_with("https://cdn2.unrealengine.com/")
                                    || v.starts_with("https://cdn1.epicgames.com/")
                            }) {
                                self.event_art = Some(art::remote(
                                    format!("publisher-{pic}"),
                                    [String::new(), pic.into(), String::new()],
                                ));
                            }
                        }
                        self.events.push((title.to_owned(), uri));
                    }
                }
            }
        }
        // The bestseller lists have priority over editorial rows. Maintain Epic's order within each.
        sections.sort_by_key(|m| match text(&m["id"]) {
            "module-content/list-top-sellers" => 0,
            "module-content/most-played" | "most-popular" => 1,
            "games-on-sale" => 2,
            _ => 3,
        });
        // Keep module membership even if one title was featured several times.
        // Do not classify recently updated titles as new releases.
        for m in &sections {
            let tab = match text(&m["id"]) {
                "module-content/list-top-sellers" => 0,
                "module-content/list-coming-soon" => 1,
                "branded-list-new-releases" | "module-content/list-top-new-releases" => 2,
                _ => continue,
            };
            for (n, item) in m["offers"].as_array().into_iter().flatten().enumerate() {
                let key = crate::model::normalize(text(&item["offer"]["title"]));
                if !key.is_empty() {
                    self.epic_sections.entry(key).or_default()[tab].get_or_insert(n);
                }
            }
        }
        let keys: HashMap<_, _> = self
            .listings()
            .map(|o| {
                (
                    crate::model::normalize(&o.name),
                    (o.id, o.cover, self.weight(o), o.tags.clone(), o.poster),
                )
            })
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mut tags = HashMap::<u32, i32>::new();
        let mut rows = vec![];
        let offers = sections
            .iter()
            .flat_map(|m| m["offers"].as_array().into_iter().flatten())
            .map(|r| &r["offer"]);
        let at = now();
        for item in offers {
            let name = text(&item["title"]).trim();
            let key = crate::model::normalize(name);
            let base_game = epic_base_game(item);
            if key.is_empty()
                || !base_game
                || item["status"] != "ACTIVE"
                || item["isCodeRedemptionOnly"] == true
                || !epic_region_allowed(item, self.region.epic())
                || seen.contains(&key)
            {
                continue;
            }
            let steam = keys.get(&key);
            let mut topics = epic_genres(item);
            if let Some((_, _, _, common, _)) = steam {
                topics.extend(common);
                topics.sort_unstable();
                topics.dedup();
            }
            let p = &item["price"]["totalPrice"];
            let (Some(original), Some(price)) =
                (p["originalPrice"].as_u64(), p["discountPrice"].as_u64())
            else {
                continue;
            };
            let preorder = epic_preorder(item)
                || self
                    .epic_sections
                    .get(&key)
                    .is_some_and(|ranks| ranks[1].is_some());
            if p["currencyCode"] != currency || price > original {
                continue;
            }
            let price_label = if price > 0 {
                let Some(label) = crate::epic_product::layout_amount(p, "discountPrice") else {
                    continue;
                };
                label
            } else if preorder {
                "Скоро".into()
            } else {
                "Бесплатно".into()
            };
            if preorder {
                let ranks = self.epic_sections.entry(key.clone()).or_default();
                ranks[1].get_or_insert(rows.len());
                ranks[2] = None;
            }
            let slug = item["catalogNs"]["mappings"]
                .as_array()
                .into_iter()
                .flatten()
                .chain(item["offerMappings"].as_array().into_iter().flatten())
                .find(|m| m["pageType"] == "productHome")
                .map(|m| text(&m["pageSlug"]))
                .unwrap_or_else(|| text(&item["productSlug"]));
            let slug = crate::epic_product::page_key(slug);
            let Some(deadline) = crate::epic_product::offer_deadline(item, at as i64) else {
                continue;
            };
            if original > 0 && price == 0 && crate::epic_product::sale_end(item).is_none() {
                continue;
            }
            let ends = deadline.map(|t| t as u64);
            if !preorder || price > 0 {
                self.epic_original.remove(&key);
                self.epic_prices.insert(
                    key.clone(),
                    EpicPrice {
                        title: name.into(),
                        slug: slug.into(),
                        label: price_label.clone(),
                        ends,
                    },
                );
            }
            // A 100% promotion has its own date-checked giveaway card.
            if original > 0 && price == 0 {
                continue;
            }
            let sale = if price == original {
                0
            } else {
                if let Some(before) = crate::epic_product::layout_amount(p, "originalPrice")
                    .filter(|s| s != &price_label)
                {
                    self.epic_original.insert(key.clone(), before);
                }
                (((original - price) as f64 / original as f64) * 100.)
                    .round()
                    .clamp(1., 99.) as u32
            };
            let tall = epic_poster(item);
            let cover = if let Some(row) = steam {
                row.1
            } else {
                let wide: Vec<_> = epic_wide(item).map(str::to_owned).collect();
                if wide.is_empty() && tall.is_none() {
                    continue;
                }
                let poster = tall.into_iter().map(str::to_owned).collect();
                let key = art::remote_choices(
                    format!("epic-deal-{}", text(&item["id"])),
                    [poster, wide, Vec::new()],
                );
                if let Some(icon) = epic_icon(item) {
                    art::remember_epic_icon(key, icon);
                }
                key
            };
            let poster = steam.and_then(|s| s.4).or_else(|| {
                if steam.is_none() && tall.is_some() {
                    Some(cover)
                } else {
                    None
                }
            });
            if let Some(value) = interests.get(&key) {
                for &tag in &topics {
                    if tag != 4182 {
                        *tags.entry(tag).or_default() += value;
                    }
                }
            }
            seen.insert(key);
            let index = rows.len();
            rows.push(EpicSale {
                epic_items: epic_items(item),
                offer: Offer {
                    tags: topics,
                    intro: one_line(text(&item["description"]))
                        .chars()
                        .take(900)
                        .collect(),
                    poster,
                    epic: true,
                    id: index as u32,
                    name: name.into(),
                    cost: price_label,
                    sale,
                    cover,
                },
                slug: slug.into(),
                steam: steam.map(|s| s.0),
                rank: index,
                score: steam.map_or(0, |s| s.2),
            });
        }
        let mut rows = collapse_epic_aliases(rows);
        for r in &mut rows {
            r.score += r.offer.tags.iter().filter_map(|t| tags.get(t)).sum::<i32>();
        }
        for (tag, weight) in tags {
            if tag < 1 << 31 {
                self.affinity
                    .entry(tag)
                    .and_modify(|score| *score = (*score).max(weight))
                    .or_insert(weight);
            }
        }
        let matches: std::collections::HashSet<_> = rows.iter().filter_map(|r| r.steam).collect();
        for r in self
            .offers
            .iter_mut()
            .chain(&mut self.new)
            .chain(&mut self.sale)
            .chain(&mut self.best)
            .chain(&mut self.coming)
            .chain(&mut self.recommended)
        {
            r.epic |= matches.contains(&r.id)
                || self
                    .epic_prices
                    .contains_key(&crate::model::normalize(&r.name));
        }
        self.epic_sales = rows;
        self.rank_epic_collections(&sections);
    }
}

fn giveaway_end(item: &Value, at: u64) -> Option<u64> {
    let price = &item["price"]["totalPrice"];
    if price["discountPrice"] != 0 {
        return None;
    }
    let stamp = |v: &Value| {
        v.as_str()?
            .parse::<jiff::Timestamp>()
            .ok()
            .and_then(|t| u64::try_from(t.as_second()).ok())
    };
    item["promotions"]["promotionalOffers"]
        .as_array()?
        .iter()
        .flat_map(|group| group["promotionalOffers"].as_array().into_iter().flatten())
        .find_map(|sale| {
            let end = stamp(&sale["endDate"])?;
            (stamp(&sale["startDate"])? <= at
                && at < end
                && sale["discountSetting"]["discountPercentage"] == 0)
                .then_some(end)
        })
}
pub(crate) type SteamTerms = HashMap<u32, crate::free_license::Offer>;

pub(crate) fn catalog_price(
    id: u32,
    v: &Value,
    cc: &str,
    terms: &mut SteamTerms,
) -> Option<(String, u32)> {
    if let Some(offer) = crate::free_license::offer(v, id, now()) {
        let sale = match offer {
            crate::free_license::Offer::Giveaway { .. } => 100,
            crate::free_license::Offer::FreeGame => 0,
        };
        terms.insert(id, offer);
        return Some(("Бесплатно".into(), sale));
    }
    terms.remove(&id);
    if v["is_free"] == true {
        return None;
    }
    steam_prices::paid(cc, &v["best_purchase_option"])
}

#[test]
fn steam_catalog_keeps_the_deadline_and_drops_replaced_promotion_terms() {
    use crate::free_license::Offer;
    use serde_json::json;
    let mut terms = SteamTerms::new();
    let ends = now() + 600;
    let mut item = json!({"appid":80,"id":80,"item_type":0,"type":0,"visible":true,
        "success":1,"release":{"steam_release_date":1},
        "best_purchase_option":{"is_free_to_keep":true,"packageid":123,"free_to_keep_ends":ends,
            "discount_pct":100,"final_price_in_cents":"0"}});
    assert_eq!(
        catalog_price(80, &item, "ua", &mut terms),
        Some(("Бесплатно".into(), 100))
    );
    assert_eq!(
        terms.get(&80),
        Some(&Offer::Giveaway { package: 123, ends })
    );
    item["best_purchase_option"]["free_to_keep_ends"] = json!(1);
    assert!(catalog_price(80, &item, "ua", &mut terms).is_none());
    assert!(terms.is_empty());
    item["best_purchase_option"] = json!({"is_free_license":true,"discount_pct":100});
    assert!(catalog_price(80, &item, "ua", &mut terms).is_none());
    item["best_purchase_option"] = json!({"final_price_in_cents":"35900","currency_code":"UAH"});
    assert_eq!(
        catalog_price(80, &item, "ua", &mut terms),
        Some(("359 ₴".into(), 0))
    );
    assert!(terms.is_empty());
}

type SteamGifts = (Vec<Offer>, SteamTerms, HashMap<u32, String>);

fn steam_gifts(cc: &str) -> SteamGifts {
    let mut terms = HashMap::new();
    let mut originals = HashMap::new();
    let path=format!("/search/results/?query&start=0&count=30&category1=998&specials=1&maxprice=free&cc={cc}&l=english&json=1");
    let Some(data) = storefront_get("store.steampowered.com", &path) else {
        return Default::default();
    };
    let ids: Vec<u32> = data["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            text(&row["logo"])
                .split_once("/apps/")?
                .1
                .split('/')
                .next()?
                .parse()
                .ok()
        })
        .collect();
    let now = super::now();
    let gifts = browse_items(&ids, cc)
        .iter()
        .filter_map(|v| {
            let id = app_id(v)?;
            if !ids.contains(&id) || terms.contains_key(&id) {
                return None;
            }
            let deal @ crate::free_license::Offer::Giveaway { .. } =
                crate::free_license::offer(v, id, now)?
            else {
                return None;
            };
            let url = card_image(v)?;
            if let Some(price) = steam_prices::original(cc, v, 100, Some(&deal)) {
                originals.insert(id, price);
            }
            terms.insert(id, deal);
            Some(Offer {
                id,
                name: text(&v["name"]).into(),
                sale: 100,
                cost: "Бесплатно".into(),
                tags: vec![],
                intro: one_line(text(&v["basic_info"]["short_description"])),
                epic: false,
                poster: register_art(v, id),
                cover: art::remote(format!("gift-{id}"), [String::new(), url, String::new()]),
            })
        })
        .collect();
    (gifts, terms, originals)
}
mod gifts;
pub(crate) fn free_games(region: Region) -> (Vec<FreeGame>, Option<(u64, Option<PathBuf>)>) {
    let cc = region.epic().to_ascii_uppercase();
    let path = format!("/freeGamesPromotions?locale=ru&country={cc}&allowCountries={cc}");
    let Some(feed) = storefront_get("store-site-backend-static.ak.epicgames.com", &path) else {
        return Default::default();
    };
    gifts::load(&feed, region, now, image_cache, |title| {
        search::steam_by_title(title, region.steam(), &crate::model::normalize(title))
            .and_then(|r| r.steam)
            .map_or(0, |p| p.0)
    })
}
#[derive(Clone)]
pub struct Ranked {
    pub offer: Offer,
    pub released: u64,
    pub date: String,
}
// Calendar arithmetic in UTC, including end-of-month clamping (31 May -> 28/29 Feb).
pub(crate) fn release_window(at: u64) -> std::ops::RangeInclusive<u64> {
    use jiff::{Timestamp, ToSpan};
    let from = Timestamp::from_second(at as i64)
        .ok()
        .and_then(|v| {
            v.to_zoned(jiff::tz::TimeZone::UTC)
                .checked_sub(3.months())
                .ok()
        })
        .map_or(at, |v| v.timestamp().as_second().max(0) as u64);
    from..=at
}

/// One bounded request for visible recommendations missing their description.
pub(crate) fn short_descriptions(ids: &[u32], cc: &str) -> HashMap<u32, String> {
    browse_items(ids, cc)
        .iter()
        .filter_map(|row| {
            let id = app_id(row)?;
            let description = one_line(text(&row["basic_info"]["short_description"]));
            (ids.contains(&id) && !description.is_empty()).then_some((id, description))
        })
        .collect()
}

pub(crate) fn browse_items(ids: &[u32], cc: &str) -> Vec<Value> {
    if ids.is_empty() {
        return vec![];
    }
    let input = serde_json::json!({"ids":ids.iter().map(|id|serde_json::json!({"appid":id})).collect::<Vec<_>>(),
        "context":{"language":"russian","country_code":cc.to_ascii_uppercase()},
        "data_request":{"include_assets":true,"include_basic_info":true,"include_release":true,"include_tag_count":8,"include_all_purchase_options":true}});
    let query =
        url::form_urlencoded::byte_serialize(input.to_string().as_bytes()).collect::<String>();
    let result = storefront_get(
        "api.steampowered.com",
        &format!("/IStoreBrowseService/GetItems/v1/?input_json={query}"),
    );
    let rows = result.map(browse_rows).unwrap_or_default();
    for row in &rows {
        if let Some(id) = app_id(row) {
            art::remember_steam_icon(id, text(&row["assets"]["community_icon"]));
        }
    }
    rows
}

// An uncached failure may be valid JSON with an unexpected top-level type.
// IndexMut on that response would panic and leave wishlist cards pending.
fn browse_rows(mut data: Value) -> Vec<Value> {
    data.pointer_mut("/response/store_items")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default()
}

#[test]
fn malformed_store_browse_responses_do_not_abort_card_loading() {
    use serde_json::json;
    for bad in [
        json!([]),
        json!("unavailable"),
        json!({"response":false}),
        json!({"response":{"store_items":"busy"}}),
    ] {
        assert!(browse_rows(bad).is_empty());
    }
    let rows = browse_rows(json!({"response":{"store_items":[{"appid":7}]}}));
    assert_eq!(rows, [json!({"appid":7})]);
}

// A landscape-only release still has a separate full-size background. Keep
// the offer's poster marker accurate while registering the hero by appid.
fn register_art(item: &Value, id: u32) -> Option<&'static str> {
    let urls = store_urls(item, id);
    let has_poster = !urls[0].is_empty();
    let key = art::remote_choices(format!("pick-{id}"), urls);
    has_poster.then_some(key)
}

pub(crate) fn asset(item: &Value, slots: &[&str]) -> Option<String> {
    let a = &item["assets"];
    let file = slots
        .iter()
        .find_map(|k| a[*k].as_str().filter(|v| !v.is_empty()))?;
    let path = match a["asset_url_format"]
        .as_str()
        .filter(|s| s.contains("${FILENAME}"))
    {
        Some(template) => template.replace("${FILENAME}", file),
        None => {
            let id = app_id(item)?;
            format!("steam/apps/{id}/{file}")
        }
    };
    Some(format!(
        "https://shared.fastly.steamstatic.com/store_item_assets/{path}"
    ))
}

impl Storefront {
    // A refresh may fail, so retire expired quotes locally even while keeping
    // the old catalog. Product::Epic and Product::Free hold stable row indices.
    pub(crate) fn refresh_offers(&mut self, at: u64) {
        use crate::free_license::Offer::Giveaway;

        for row in &mut self.epic_sales {
            let key = crate::model::normalize(&row.offer.name);
            if self
                .epic_prices
                .get(&key)
                .is_some_and(|price| price.current(&row.offer.name, &row.slug, at).is_none())
            {
                row.offer.sale = 0;
                row.offer.cost = "Уточнить".into();
            }
        }
        self.epic_prices
            .retain(|_, price| price.ends.is_none_or(|end| end > at));
        self.epic_original
            .retain(|key, _| self.epic_prices.contains_key(key));
        // A faster giveaway feed or a newer listing can supersede a paid
        // chart quote. Keep that game in its own section, off the paid shelf.
        self.chart.retain(|rank| {
            rank.offer.sale < 100
                && crate::product::paid_label(&rank.offer.cost)
                && !self.gift_terms.get(&rank.offer.id).is_some_and(|t| t.live(at))
        });
        for row in self
            .offers
            .iter_mut()
            .chain(&mut self.new)
            .chain(&mut self.best)
            .chain(&mut self.coming)
            .chain(&mut self.sale)
            .chain(&mut self.recommended)
            .chain(&mut self.extra)
        {
            let terms = self.gift_terms.get(&row.id);
            if terms.is_some_and(|t| !t.live(at))
                || row.sale >= 100 && !matches!(terms, Some(Giveaway { .. }))
            {
                // A fresh paid quote may already supersede the giveaway.
                if !crate::product::paid_label(&row.cost) {
                    row.cost = "Уточнить цену".into();
                }
                if row.sale >= 100 {
                    row.sale = 0;
                }
            }
        }
        self.next_offer_change = self
            .epic_prices
            .values()
            .filter_map(|p| p.ends)
            .chain(self.epic.iter().map(|g| g.ends))
            .chain(self.upcoming.as_ref().map(|(start, _)| *start))
            .chain(self.gift_terms.values().filter_map(|t| match t {
                Giveaway { ends, .. } => Some(*ends),
                _ => None,
            }))
            .filter(|&time| time > at)
            .min();
    }

    pub fn listings(&self) -> impl Iterator<Item = &Offer> {
        self.editorial().chain(&self.extra)
    }
    pub fn editorial(&self) -> impl Iterator<Item = &Offer> {
        self.offers
            .iter()
            .chain(&self.new)
            .chain(&self.best)
            .chain(&self.coming)
            .chain(&self.sale)
            .chain(self.chart.iter().map(|rank| &rank.offer))
            .chain(&self.recommended)
    }
    pub fn weight(&self, item: &Offer) -> i32 {
        item.tags
            .iter()
            .filter_map(|id| self.affinity.get(id))
            .sum()
    }
    #[cfg(test)]
    fn add_recommendations(&mut self, cc: &str, ids: &[u32], assets: &HashMap<u32, Value>) {
        let charts = collections::Charts::from_assets(assets.clone());
        self.apply_charts(cc, &charts, ids, &Default::default());
    }
}

#[cfg(any(test, feature = "previews"))]
pub(crate) fn major_releases(cc: &str) -> Vec<Ranked> {
    ranked_offers(cc).0
}

// Unlike the library's calendar-month history, the home shelves use elapsed days.
const RELEASE_DAY: u64 = 86_400;

fn ranked_offers(cc: &str) -> (Vec<Ranked>, HashMap<u32, String>) {
    let at = now();
    // Stable URLs let successive launches share the two-hour storefront cache.
    let bucket = at / 7200 * 7200;
    let input = serde_json::json!({
        "context": {"country_code": cc.to_ascii_uppercase(), "language": "russian"},
        "query": {"count": 100, "sort": 10, "filters": {
            "global_long_term_top_n_sellers": 300,
            "released_only": true, "type_filters": {"include_games": true},
            "content_descriptors_excluded": [3,4],
            "release_date_filter": {"release_date_type": 1,
                "start_date": bucket.saturating_sub(90 * RELEASE_DAY), "end_date": bucket+7200}
        }},
        "data_request": {"include_assets":true, "include_release":true,"include_reviews":true,
            "include_tag_count":8, "include_basic_info":true, "include_all_purchase_options":true}
    });
    let query =
        url::form_urlencoded::byte_serialize(input.to_string().as_bytes()).collect::<String>();
    let path = format!("/IStoreQueryService/Query/v1/?input_json={query}");
    let Some(data) = storefront_get("api.steampowered.com", &path) else {
        return Default::default();
    };
    releases(&data["response"]["store_items"], at, cc)
}

// Require a priced standalone package in this market. Some free games offer
// paid bundles or upgrades, so a price string alone is not proof of purchase.
fn paid_base_game(row: &Value) -> bool {
    let option = &row["best_purchase_option"];
    let amount = &option["final_price_in_cents"];
    let cents = amount.as_u64().or_else(|| amount.as_str()?.parse().ok());
    if !matches!(cents, Some(1..))
        || option["packageid"].as_u64().unwrap_or_default() == 0
        || option["bundleid"].as_u64().unwrap_or_default() != 0
        || option["must_purchase_as_set"] == true
        || option["is_free_to_keep"] == true
        || option["is_free_license"] == true
        || option["discount_pct"].as_u64().unwrap_or_default() >= 100
        || [
            "is_free",
            "is_free_temporarily",
            "is_demo",
            "is_playtest",
            "is_dlc",
            "is_free_weekend",
        ]
        .iter()
        .any(|k| row[*k] == true)
    {
        return false;
    }
    // A standalone prologue can have the same item type as a retail game.
    [text(&row["name"]), text(&option["purchase_option_name"])]
        .iter()
        .all(|s| {
            let name = s.to_lowercase();
            !name.split(|c: char| !c.is_alphanumeric()).any(|part| {
                matches!(
                    part,
                    "demo"
                        | "playtest"
                        | "prologue"
                        | "trial"
                        | "dlc"
                        | "демо"
                        | "демоверсия"
                        | "пролог"
                        | "плейтест"
                )
            }) && ![
                "free to play",
                "free edition",
                "starter pack",
                "early access",
                "open beta",
                "closed beta",
                "пробная версия",
                "ранний доступ",
            ]
            .iter()
            .any(|token| name.contains(token))
        })
}

// Neither an update, nor a store relisting, nor graduation from early
// access may reset the original release date of the game.
fn first_launch(row: &Value) -> Option<(u64, u64, u64)> {
    let summary = &row["reviews"]["summary_filtered"];
    let reviews = summary["review_count"].as_u64()?;
    let positive = summary["percent_positive"].as_u64()?;
    if row["type"] != 0
        || row["item_type"] != 0
        || row["visible"] != true
        || row["is_coming_soon"] == true
        || row["is_early_access"] == true
        || row["parent_appid"].as_u64().unwrap_or(0) > 0
        || !paid_base_game(row)
        || reviews < 1000
        || !(75..=100).contains(&positive)
        || row["content_descriptorids"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|d| *d == 3 || *d == 4)
    {
        return None;
    }
    Some((original_launch(&row["release"])?, reviews, positive))
}

fn original_launch(release: &Value) -> Option<u64> {
    if release["is_coming_soon"] == true
        || release["is_early_access"] == true
        || release["release_from_early_access_date"]
            .as_u64()
            .unwrap_or(0)
            > 0
    {
        return None;
    }
    let mut launch = release["steam_release_date"].as_u64().filter(|v| *v > 0)?;
    for key in ["original_release_date", "original_steam_release_date"] {
        if let Some(date) = release[key].as_u64().filter(|v| *v > 0) {
            launch = launch.min(date);
        }
    }
    Some(launch)
}

// Compare regular prices only within this regional result. For a small sample
// the upper tail is unstable. Cap it against the upper quartile for larger sets.
fn release_price_anchor(prices: &mut [u64]) -> u64 {
    if prices.len() < 8 {
        return 0;
    }
    prices.sort_unstable();
    let last = prices.len() - 1;
    prices[last * 9 / 10].min(prices[last * 3 / 4].saturating_mul(2))
}

fn releases(rows: &Value, at: u64, cc: &str) -> (Vec<Ranked>, HashMap<u32, String>) {
    struct Candidate<'a> {
        row: &'a Value,
        id: u32,
        name: &'a str,
        released: u64,
        cost: String,
        sale: u32,
        original: Option<String>,
        price: u64,
        acclaimed: bool,
        rank: i64,
    }

    let mut ids = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    let mut originals = HashMap::new();
    let mut candidates: Vec<_> = rows
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(position, row)| {
            let id = app_id(row)?;
            let name = text(&row["name"]).trim();
            let (released, reviews, positive) = first_launch(row)?;
            let age = at.checked_sub(released)?;
            let option = &row["best_purchase_option"];
            let (cost, sale) = steam_prices::paid(cc, option)?;
            let original = steam_prices::original(cc, row, sale, None);
            // Only a validated original in this market can raise the price
            // used for selection. The card still displays today's sale.
            let price = if original.is_some() {
                &option["original_price_in_cents"]
            } else {
                &option["final_price_in_cents"]
            };
            let price = price.as_u64().or_else(|| price.as_str()?.parse().ok())?;
            if name.is_empty()
                || hardware(row)
                || age >= 90 * RELEASE_DAY
                || row["release"]["steam_release_date"].as_u64()? > at
                || !ids.insert(id)
                || !names.insert(crate::model::normalize(name))
            {
                return None;
            }
            // Steam supplies the sales ordering. Give well-reviewed titles
            // a bounded boost, with diminishing returns for very large counts.
            let score = positive + 3 * u64::from(reviews.ilog2().min(17));
            Some(Candidate {
                row, id, name, released, cost, sale, original, price,
                acclaimed: positive >= 90 && reviews >= 5000,
                rank: position as i64 - score as i64,
            })
        })
        .collect();
    let mut prices: Vec<_> = candidates.iter().map(|c| c.price).collect();
    let anchor = release_price_anchor(&mut prices);
    // Keep acclaimed independent releases down to 22% of the local anchor,
    // after the main releases (40% and up) in each date window.
    let main = (u128::from(anchor) * 40).div_ceil(100) as u64;
    let indie = (u128::from(anchor) * 22).div_ceil(100) as u64;
    candidates.retain(|c| c.price >= main || (c.acclaimed && c.price >= indie));
    candidates.sort_by_key(|c| (at - c.released >= 30 * RELEASE_DAY, c.price < main, c.rank));
    let list = candidates
        .into_iter()
        .map(|candidate| {
            let Candidate { row, id, name, released, cost, sale, original, .. } = candidate;
            art::remember_steam_icon(id, text(&row["assets"]["community_icon"]));
            let cover = art::remote_choices(format!("release-{id}"), store_urls(row, id));
            if let Some(price) = original {
                originals.insert(id, price);
            }
            let offer = Offer {
                id,
                name: name.to_string(),
                cover,
                poster: Some(cover),
                epic: false,
                sale,
                cost,
                intro: one_line(text(&row["basic_info"]["short_description"])),
                tags: row["tagids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_u64().map(|t| t as u32))
                    .collect(),
            };
            Ranked {
                offer,
                released,
                date: release_label(released),
            }
        })
        .collect();
    (list, originals)
}
pub(crate) fn release_label(stamp: u64) -> String {
    let date = jiff::Timestamp::from_second(stamp as i64)
        .unwrap()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date();
    let months = [
        "янв", "фев", "мар", "апр", "мая", "июн", "июл", "авг", "сен", "окт", "ноя", "дек",
    ];
    format!("{} {}", date.day(), months[date.month() as usize - 1])
}

#[test]
fn ranking_uses_original_launch_and_only_popular_full_games() {
    use serde_json::json;
    let at = 1717113600u64; // 31 May 2024
    let calendar = *release_window(at).start();
    assert_eq!(calendar, 1709164800);
    assert_eq!(release_label(calendar), "29 фев");
    let min = at - 90 * RELEASE_DAY + 1;
    let row = |id: u32, time: u64| {
        json!({"appid":id,"name":format!("Game {id}"),"type":0,"item_type":0,
        "visible":true,"best_purchase_option":{"packageid":55,"final_price_in_cents":"1999","formatted_final_price":"19,99 €"},"release":{"steam_release_date":time},"reviews":{"summary_filtered":{"review_count":1000,"percent_positive":75}}})
    };
    let mut rows = vec![
        row(7, min),
        row(1, min - 1),
        row(2, at + 1),
        row(3, at),
        row(7, at),
        row(5, 0),
    ];
    for (index, (path, value)) in [
        ("/type", json!(4)),
        ("/type", json!(8)),
        ("/item_type", json!(2)),
        ("/release/is_coming_soon", json!(true)),
        ("/release/is_early_access", json!(true)),
        ("/is_early_access", json!(true)),
        ("/release/release_from_early_access_date", json!(at)),
        ("/release/original_release_date", json!(min - 10)),
        ("/release/original_steam_release_date", json!(min - 10)),
        ("/reviews/summary_filtered/review_count", json!(999)),
        ("/reviews/summary_filtered/percent_positive", json!(74)),
        ("/reviews/summary_filtered/percent_positive", json!(101)),
        ("/reviews/summary_filtered/percent_positive", json!("95")),
        ("/reviews/summary_filtered/percent_positive", Value::Null),
        ("/reviews/summary_filtered", json!({"review_count":50000})),
        ("/best_purchase_option/currency_code", json!("USD")),
        ("/parent_appid", json!(101)),
        ("/name", json!("A Game: Demo")),
        ("/name", json!("Пролог - игра")),
        ("/is_free", json!(true)),
        ("/is_demo", json!(true)),
        ("/is_free_weekend", json!(true)),
        ("/best_purchase_option", Value::Null),
        ("/best_purchase_option/final_price_in_cents", json!("0")),
        ("/best_purchase_option/final_price_in_cents", json!(0)),
        (
            "/best_purchase_option/final_price_in_cents",
            json!("unknown"),
        ),
        ("/best_purchase_option/bundleid", json!(1)),
        ("/best_purchase_option/is_free_license", json!(true)),
        ("/best_purchase_option/is_free_to_keep", json!(true)),
        (
            "/best_purchase_option/purchase_option_name",
            json!("Game Trial"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut bad = row(40 + index as u32, at);
        let (prefix, k) = path.rsplit_once('/').unwrap();
        bad.pointer_mut(prefix).unwrap()[k] = value;
        rows.push(bad);
    }
    rows[0]["best_purchase_option"]["discount_pct"] = json!(50);
    rows[0]["best_purchase_option"]["formatted_original_price"] = json!("39,99 €");
    rows[0]["best_purchase_option"]["original_price_in_cents"] = json!("3999");
    let (list, originals) = releases(&json!(rows), at, "nl");
    assert_eq!(originals[&7], "39,99 €");
    assert_eq!(list.iter().map(|r| r.offer.id).collect::<Vec<_>>(), [3, 7]);
    assert!(!release_window(at + 1).contains(&calendar));
}

#[test]
fn ranking_uses_local_regular_prices_and_keeps_acclaimed_indies() {
    use serde_json::json;
    assert_eq!(release_price_anchor(&mut [999; 7]), 0);
    assert_eq!(release_price_anchor(&mut [100, 100, 100, 100, 100, 100, 9999, u64::MAX]), 200);
    let at = 1_800_000_000;
    let row = |id: u32, days: u64, price: u64, reviews: u64, positive: u64| {
        json!({
            "appid":id, "name":format!("Game {id}"), "type":0, "item_type":0, "visible":true,
            "best_purchase_option":{"packageid":id, "final_price_in_cents":price,
                "formatted_final_price":format!("{} ₴", price / 100)},
            "release":{"steam_release_date":at-days*RELEASE_DAY},
            "reviews":{"summary_filtered":{"review_count":reviews, "percent_positive":positive}}
        })
    };
    let mut sale = row(9, 29, 10000, 2000, 80);
    let offer = &mut sale["best_purchase_option"];
    offer["discount_pct"] = json!(90);
    offer["original_price_in_cents"] = json!("100000");
    offer["formatted_original_price"] = json!("1000 ₴");
    let rows = json!([
        row(1, 1, 8900, 60000, 99),
        row(2, 30, 100000, 1000, 75),
        row(3, 30, 100000, 20000, 95),
        row(4, 30, 22000, 5000, 90),
        row(5, 1, 21999, 90000, 99),
        row(6, 1, 39999, 4999, 90),
        row(7, 1, 39999, 5000, 89),
        row(8, 30, 40000, 1000, 75),
        sale
    ]);
    let (list, originals) = releases(&rows, at, "ua");
    assert_eq!(list.iter().map(|r| r.offer.id).collect::<Vec<_>>(), [9, 3, 2, 8, 4]);
    assert_eq!(originals[&9], "1000 ₴");
    assert_eq!(list[0].offer.cost, "100 ₴");
}

fn featured(region: Region) -> Storefront {
    let mut page = Storefront {
        region,
        ..Default::default()
    };
    let cc = region.steam();
    let path = format!("/api/featuredcategories/?cc={cc}&l=russian");
    if let Some(v) = storefront_get("store.steampowered.com", &path) {
        for (key, group) in [
            ("specials", &mut page.offers),
            ("new_releases", &mut page.new),
            ("top_sellers", &mut page.best),
            ("coming_soon", &mut page.coming),
        ] {
            let mut seen = std::collections::HashSet::new();
            let mut names = std::collections::HashSet::new();
            for item in v[key]["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["type"] == 0)
            {
                let Some(id) = item["id"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|&n| is_steam_game_id(n))
                else {
                    continue;
                };
                let name = text(&item["name"]).trim();
                if name.is_empty()
                    || hardware(item)
                    || !seen.insert(id)
                    || !names.insert(crate::model::recommendation_key(name))
                {
                    continue;
                }
                let Some(url) = ["large_capsule_image", "header_image"]
                    .into_iter()
                    .filter_map(|f| item[f].as_str())
                    .find(|u| u.starts_with("https://"))
                else {
                    continue;
                };
                let (cost, sale, original) =
                    steam_prices::featured(cc, item).unwrap_or_else(|| ("В Steam".into(), 0, None));
                if let Some(price) = original {
                    page.steam_original.entry(id).or_insert(price);
                }
                group.push(Offer {
                    tags: vec![],
                    intro: one_line(text(&item["short_description"])),
                    poster: None,
                    epic: false,
                    id,
                    name: name.into(),
                    cost,
                    sale,
                    cover: crate::art::remote(
                        format!("deal-{id}"),
                        [String::new(), url.into(), String::new()],
                    ),
                });
                if group.len() == if key == "new_releases" { 20 } else { 10 } {
                    break;
                }
            }
        }
    }
    page
}
enum CatalogUpdate {
    Featured(Box<Storefront>),
    Steam(Box<Storefront>),
    EpicPreview(Value),
    Epic(Option<Value>),
    SteamGifts(SteamGifts),
    EpicGifts(Vec<FreeGame>, Option<(u64, Option<PathBuf>)>),
}

// The small giveaway feeds can arrive seconds before the full storefronts.
// Keep them separate from the replaceable Steam base and attach them only
// to outgoing snapshots, so updates cannot erase a feed or duplicate a row.
#[derive(Default)]
struct Giveaways {
    steam: Option<SteamGifts>,
    epic: Option<Vec<FreeGame>>,
    upcoming: Option<(u64, Option<PathBuf>)>,
}

impl Giveaways {
    fn apply(&self, page: &mut Storefront) {
        if let Some((games, terms, originals)) = &self.steam {
            page.gifts.clone_from(games);
            for (&id, &term) in terms {
                if page.gift_terms.insert(id, term) != Some(term) {
                    page.steam_original.remove(&id);
                }
            }
            page.steam_original.extend(originals.clone());
        }
        if let Some(games) = &self.epic {
            page.epic.clone_from(games);
            page.upcoming.clone_from(&self.upcoming);
        }
    }
}

fn merge_catalog(
    region: Region,
    local_tastes: &HashMap<String, i32>,
    seeds: &[crate::epic_recommendations::Seed],
    updates: impl IntoIterator<Item = CatalogUpdate>,
    publish: impl Fn(Storefront),
) -> Storefront {
    let mut steam_ready = !region.includes(Store::Steam);
    let mut epic_ready = !region.includes(Store::Epic);
    let mut page = Storefront {
        region,
        ..Default::default()
    };
    let mut layout = None;
    let mut cached = None;
    let mut preview = None;
    let mut gifts = Giveaways::default();
    for update in updates {
        let catalog_changed = match update {
            CatalogUpdate::Featured(steam) => {
                page = *steam;
                true
            }
            CatalogUpdate::Steam(steam) => {
                page = *steam;
                steam_ready = true;
                true
            }
            CatalogUpdate::EpicPreview(data) => {
                if epic_ready {
                    continue;
                }
                cached = Some(data);
                true
            }
            CatalogUpdate::Epic(epic) => {
                epic_ready = true;
                if let Some(data) = epic.filter(|v| epic_layout_usable(v, region.epic())) {
                    #[cfg(not(test))]
                    crate::epic_product::remember_layout(
                        &region.epic().to_ascii_uppercase(),
                        &data,
                    );
                    layout = Some(data);
                    cached = None;
                    preview = None;
                    true
                } else {
                    // The last valid frame is still displayed. Signal completion
                    // in the final snapshot without redrawing this same frame.
                    continue;
                }
            }
            CatalogUpdate::SteamGifts(feed) => {
                let empty = feed.0.is_empty();
                gifts.steam = Some(feed);
                if empty {
                    continue;
                }
                false
            }
            CatalogUpdate::EpicGifts(games, upcoming) => {
                let empty = games.is_empty() && upcoming.is_none();
                gifts.epic = Some(games);
                gifts.upcoming = upcoming;
                if empty {
                    continue;
                }
                false
            }
        };
        // Never mix cached rankings or discounts into the live base.
        // A new Steam snapshot may add matches while Epic is still loading.
        if catalog_changed {
            if let Some(data) = &layout {
                page.epic_promos(data, local_tastes);
                page.epic_reasons =
                    crate::epic_recommendations::rank(data, seeds, &mut page.epic_sales);
            } else if let Some(data) = &cached {
                preview = epic_preview::combine(&page, data, local_tastes, seeds);
            }
        }
        if steam_ready
            && epic_ready
            && (!region.includes(Store::Steam) || gifts.steam.is_some())
            && (!region.includes(Store::Epic) || gifts.epic.is_some())
        {
            continue;
        }
        let visible = preview.as_ref().unwrap_or(&page);
        if visible.listings().next().is_some()
            || !visible.epic_sales.is_empty()
            || gifts
                .steam
                .as_ref()
                .is_some_and(|(games, _, _)| !games.is_empty())
            || gifts.epic.as_ref().is_some_and(|games| !games.is_empty())
        {
            let mut partial = visible.clone();
            gifts.apply(&mut partial);
            partial.refresh_offers(now());
            publish(partial);
        }
    }
    let mut page = preview.unwrap_or(page);
    gifts.apply(&mut page);
    page
}

// Publish the final catalog once. Return true only if a seasonal header
// arrived later and the caller should update that flag in place.
// Resolve the anonymous Steam country on its own workers so even a slow
// Steam landing page cannot delay dispatch or consumption of Epic data.
pub fn store_stream(
    region: Region,
    interests: &[(u32, i32)],
    local_tastes: &HashMap<String, i32>,
    discovery: DiscoveryRequest,
    publish: impl Fn(Storefront),
) -> bool {
    let steam = region.includes(Store::Steam);
    let epic = region.includes(Store::Epic);
    std::thread::scope(|scope| {
        // Optional community mappings run alongside the official sources.
        let _aliases = (steam && epic).then(|| scope.spawn(search::catalog_keys));
        // Stream a usable page as soon as either source responds. Waiting
        // on the Steam discovery request here can cost an Epic-only purchase
        // several seconds even when its catalog is already in the disk cache.
        let (send, ready) = std::sync::mpsc::channel();
        if epic {
            let tx = send.clone();
            scope.spawn(move || {
                let path = format!(
                    "/storefrontLayout?locale=ru&country={}",
                    region.epic().to_ascii_uppercase()
                );
                if let Some(cached) = epic_preview::load(&path) {
                    let _ = tx.send(CatalogUpdate::EpicPreview(cached));
                }
                let data = storefront_get(epic_preview::HOST, &path);
                let _ = tx.send(CatalogUpdate::Epic(data));
            });
        }
        if steam {
            let charts = scope.spawn(|| collections::Charts::load(region.steam()));
            let personal = scope.spawn(|| discovery.steam_ids());
            let ranks = scope.spawn(|| ranked_offers(region.steam()));
            let tx = send.clone();
            scope.spawn(move || {
                let mut page = featured(region);
                if page.listings().next().is_some() {
                    let _ = tx.send(CatalogUpdate::Featured(Box::new(page.clone())));
                }
                page.enrich(
                    region.steam(),
                    interests,
                    &personal.join().unwrap_or_default(),
                    charts.join().unwrap_or_default(),
                );
                let (mut chart, originals) = ranks.join().unwrap_or_default();
                for rank in &mut chart {
                    let id = rank.offer.id;
                    if let Some(card) = page.listings().find(|o| o.id == id) {
                        rank.offer.sale = card.sale;
                        rank.offer.cost.clone_from(&card.cost);
                    }
                }
                for (id, price) in originals {
                    if !page.listings().any(|o| o.id == id) {
                        page.steam_original.insert(id, price);
                    }
                }
                page.chart = chart;
                if epic {
                    let titles = search::catalog_keys();
                    for row in &mut page.chart {
                        row.offer.epic = titles.contains(&crate::model::normalize(&row.offer.name));
                    }
                }
                let _ = tx.send(CatalogUpdate::Steam(Box::new(page)));
            });
        }
        if steam {
            let tx = send.clone();
            scope.spawn(move || {
                let _ = tx.send(CatalogUpdate::SteamGifts(steam_gifts(region.steam())));
            });
        }
        if epic {
            let tx = send.clone();
            scope.spawn(move || {
                let (games, upcoming) = free_games(region);
                let _ = tx.send(CatalogUpdate::EpicGifts(games, upcoming));
            });
        }
        drop(send);
        let season = scope.spawn(|| {
            if !steam {
                return false;
            }
            native::store_header(&format!("/?l=russian&cc={}", region.steam())).is_some_and(
                |html| {
                    html.split_once("<body ")
                        .and_then(|(_, part)| part.split_once('>'))
                        .is_some_and(|(body, _)| body.contains("seasonal_sale"))
                },
            )
        });
        let mut page = merge_catalog(region, local_tastes, &discovery.epic, ready, &publish);
        page.refresh_offers(now());
        page.complete = true;
        if season.is_finished() {
            page.seasonal = season.join().unwrap_or_default();
            publish(page);
            false
        } else {
            publish(page);
            season.join().unwrap_or_default()
        }
    })
}

#[test]
fn discovery_hydrates_non_sale_games_without_adding_ineligible_software() {
    use serde_json::json;
    let mut assets = HashMap::new();
    for id in 1..=11 {
        let mut v = json!({"appid":id,"id":id,"success":1,"release":{"steam_release_date":1},
            "item_type":0, "type":0,"visible":true,"name":format!("Game {id}"),
            "assets":{"main_capsule":"art.jpg","asset_url_format":"steam/apps/1/${FILENAME}"},
            "best_purchase_option":{"currency_code":"UAH","final_price_in_cents":"41900","formatted_final_price":"419 ₴"}});
        match id {
            2 => v["visible"] = json!(false),
            3 => v["parent_appid"] = json!(8),
            4 => v["type"] = json!(4),
            5 => v["release"] = json!({"is_coming_soon":true}),
            6 => v["content_descriptorids"] = json!([3]),
            7 => v["appid"] = json!(77),
            8 => v["item_type"] = json!(2),
            9 => v["best_purchase_option"] = Value::Null,
            10 => v["is_free"] = json!(true),
            _ => {}
        }
        assets.insert(id, v);
    }
    let mut shop = Storefront::default();
    let ranks = [11, 11, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12];
    shop.add_recommendations("ua", &ranks, &assets);
    assert_eq!(
        shop.listings().map(|o| o.id).collect::<Vec<_>>(),
        [11, 1, 10]
    );
    assert_eq!(shop.steam_ranks[&11], 0);
    assert_eq!(shop.steam_ranks[&1], 3);
    assert_eq!(shop.recommended[0].cost, "419 ₴");
    assert_eq!(shop.recommended[2].cost, "Бесплатно");
    assert_eq!(
        shop.gift_terms.get(&10),
        Some(&crate::free_license::Offer::FreeGame)
    );
}

#[test]
#[ignore = "Read-only public Steam StoreBrowse for regional recommendations"]
fn steam_recommendation_art_and_purchases_use_public_catalog_data() {
    let ids = [367520, 1091500, 413150, 620, 1145360, 730];
    let entries = browse_items(&ids, "ua");
    let rows = entries
        .into_iter()
        .filter_map(|row| Some((u32::try_from(row["appid"].as_u64()?).ok()?, row)))
        .collect::<HashMap<_, _>>();
    let mut page = Storefront::default();
    page.add_recommendations("ua", &ids, &rows);
    assert!(
        page.recommended.len() >= 3,
        "{} of {} Steam app rows usable",
        page.recommended.len(),
        rows.len()
    );
    assert!(page.recommended.iter().any(|o| o.cost.contains('₴')));
    assert!(page
        .recommended
        .iter()
        .all(|o| !o.name.is_empty() && o.cover != "custom"));
}

#[test]
fn store_text_and_categories() {
    use serde_json::json;
    assert_eq!(one_line("A <br/> B\r\n&amp; C"), "A B & C");
    assert!(hardware(&json!({"name":"Steam Frame"})));
    assert!(hardware(&json!({"name":"Steam Deck™ OLED"})));
    assert!(!hardware(&json!({"name":"SteamWorld Dig 2"})));
    assert!(hardware(&json!({"name":"New device","best_purchase_option":{"requires_shipping":true}})));
    assert!(!hardware(&json!({"name":"Steam Deck Builder","best_purchase_option":{"requires_shipping":false}})));
}
#[cfg(test)]
mod profile_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn epic_game_icons_require_an_explicit_trusted_icon() {
        let mut offer = json!({"keyImages":[
            {"type":"OfferImageWide","url":"https://cdn1.epicgames.com/wide.png"},
            {"type":"Thumbnail","url":"https://cdn1.epicgames.com/thumb.png"},
            {"type":"Icon","url":"https://cdn1.epicgames.com.invalid/icon.png"}
        ]});
        assert_eq!(epic_icon(&offer), None);
        let icon = "https://cdn1.epicgames.com/icon.png";
        offer["keyImages"][2]["url"] = json!(icon);
        assert_eq!(epic_icon(&offer), Some(icon));
    }

    #[test]
    fn epic_offer_ids_are_never_catalog_item_ids() {
        let offer = json!({
            "id": "checkout-offer", "namespace": "owner",
            "items": [
                {"id": "game"},
                {"namespace": "other", "id": "game"},
                {"catalogItemId": "game"},
                {"id": "bad:artifact"}, {"id": ""},
                {"id": 77}
            ]
        });
        assert_eq!(epic_items(&offer), ["other:game", "owner:game"]);
        assert!(epic_items(&json!({"namespace":"owner","id":"checkout-offer"})).is_empty());
        assert_eq!(
            epic_items(&json!({"namespace":"owner","catalogItemId":"specific"})),
            ["owner:specific"]
        );
    }

    #[test]
    fn offer_deadlines_include_reveals_and_expire_only_unconfirmed_free_quotes() {
        use crate::free_license::Offer::{FreeGame, Giveaway};
        let row = |id, sale, cost: &str| Offer {
            id,
            sale,
            name: format!("Game {id}"),
            cost: cost.into(),
            epic: false,
            tags: vec![],
            intro: String::new(),
            cover: "custom",
            poster: None,
        };
        let mut page = Storefront {
            offers: vec![row(10, 100, "Бесплатно"), row(11, 0, "Бесплатно")],
            extra: vec![row(10, 0, "Бесплатно"), row(12, 100, "Бесплатно")],
            recommended: vec![row(10, 50, "49 ₴")],
            chart: [
                row(10, 50, "49 ₴"),
                row(11, 0, "29 ₴"),
                row(12, 100, "Бесплатно"),
                row(13, 0, "Бесплатно"),
                row(14, 30, "99 ₴"),
            ].map(|offer| Ranked { offer, released: 1, date: String::new() }).to_vec(),
            upcoming: Some((120, None)),
            gift_terms: [
                (
                    10,
                    Giveaway {
                        package: 8,
                        ends: 130,
                    },
                ),
                (11, FreeGame),
            ]
            .into(),
            ..Default::default()
        };
        page.refresh_offers(100);
        assert_eq!(page.chart.iter().map(|r| r.offer.id).collect::<Vec<_>>(), [14]);
        assert_eq!(page.next_offer_change, Some(120));
        assert_eq!(page.extra[1].sale, 0);
        assert_ne!(page.extra[1].cost, "Бесплатно");
        page.refresh_offers(120);
        assert_eq!(page.next_offer_change, Some(130));
        assert_eq!(page.offers[0].sale, 100);
        page.refresh_offers(130);
        assert_eq!(page.next_offer_change, None);
        assert_eq!(page.offers[0].sale, 0);
        assert_ne!(page.offers[0].cost, "Бесплатно");
        assert_ne!(page.extra[0].cost, "Бесплатно");
        assert_eq!(page.offers[1].cost, "Бесплатно");
        assert_eq!(page.recommended[0].cost, "49 ₴");
        assert_eq!(page.recommended[0].sale, 50);
    }

    #[test]
    fn epic_promo_needs_a_live_deadline_and_a_matching_product() {
        let mut offer = json!({"title":"Orbit Standard Edition","offerType":"BASE_GAME","status":"ACTIVE","id":"a",
            "namespace":"ns","productSlug":"orbit/home","items":[{"id":"base-game"}],
            "price":{"totalPrice":{"currencyCode":"USD","originalPrice":800,"discountPrice":0}}});
        let catalog = |row: &Value| {
            let data = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
                {"id":"games-on-sale","offers":[{"offer":row}]}
            ]}}}});
            let mut page = Storefront {
                region: Region::test_market("us"),
                ..Default::default()
            };
            page.epic_promos(&data, &HashMap::new());
            page
        };
        assert!(catalog(&offer).epic_prices.is_empty());
        offer["price"]["lineOffers"] =
            json!([{"appliedRules":[{"endDate":"2020-01-01T00:00:00Z"}]}]);
        assert!(catalog(&offer).epic_prices.is_empty());
        offer["price"]["lineOffers"][0]["appliedRules"][0]["endDate"] =
            json!("2099-01-01T00:00:00Z");
        let page = catalog(&offer);
        let price = &page.epic_prices["orbit"];
        let end = price.ends.unwrap();
        assert_eq!(price.current("Orbit", "orbit", end - 1), Some("Бесплатно"));
        assert_eq!(price.current("Orbit", "/p/orbit/home/", end - 1), Some("Бесплатно"));
        assert!(price.current("Orbit", "p/orbit--deluxe/", end - 1).is_none());
        assert!(price.current("Orbit", "orbit", end).is_none());
        assert!(price.current("Orbit", "orbit-two", end - 1).is_none());
        assert!(price.current("Orbit", "", end - 1).is_none());
    }

    #[test]
    fn localized_epic_aliases_preserve_the_linked_title_and_distinct_editions() {
        let offer = |title: &str, slug: &str, extra: &str| {
            json!({"offer":{
                "title":title,"offerType":"BASE_GAME","status":"ACTIVE","id":title,
                "namespace":"ns","items":[{"id":"base"},{"id":extra}],
                "productSlug":slug,
                "keyImages":[{"type":"OfferImageWide","url":"https://cdn1.epicgames.com/test.jpg"}],
                "price":{"totalPrice":{"currencyCode":"USD","originalPrice":800,"discountPrice":400,"fmtPrice":{"discountPrice":"$4"}}}
            }})
        };
        let data = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
            {"id":"games-on-sale","offers":[
                offer("Орбита", "orbit/home", "base"),
                offer("Orbit", "orbit", "base"),
                offer("Orbit Deluxe", "orbit", "extra"),
                offer("Orbit Classic", "orbit-classic", "base")
            ]}
        ]}}}});
        let mut page = Storefront {
            region: Region::test_market("us"),
            ..Default::default()
        };
        page.epic_promos(&data, &HashMap::new());
        assert_eq!(page.epic_sales.len(), 3);
        assert_eq!(page.epic_sales[1].epic_items, ["ns:base", "ns:extra"]);
        assert_eq!(page.epic_sales[2].slug, "orbit-classic");
        let mut linked = page.epic_sales[0].clone();
        linked.steam = Some(42);
        linked.offer.name = "Orbit".into();
        page.epic_sales.push(linked);
        let rows = collapse_epic_aliases(page.epic_sales);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].steam, Some(42));
        assert_eq!(rows[0].offer.name, "Orbit");
        assert!(rows
            .iter()
            .enumerate()
            .all(|(i, r)| r.offer.id as usize == i));
    }

    #[test]
    fn epic_campaigns_filter_currency_duplicates_and_unsupported_links() {
        let offer = |title: &str, price: usize, currency: &str| {
            let item = match title {
                "Best" => "best",
                "No discount" => "regular",
                _ => "base-game",
            };
            json!({"offer":{
                "title":title,"offerType":"BASE_GAME","status":"ACTIVE","id":title,
                "namespace":"ns","items":[{"id":item}],
                "keyImages":[{"type":"OfferImageWide","url":"https://cdn1.epicgames.com/test.jpg"}],
                "tags":[{"id":"520"}],
                "catalogNs":{"mappings":[{"pageType":"productHome","pageSlug":"some-game"}]},
                "price":{"totalPrice":{"currencyCode":currency,"originalPrice":800,"discountPrice":price,"fmtPrice":{"discountPrice":"2 ₴"}}}
            }})
        };
        let data = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
            {"id":"games-on-sale","offers":[offer("Example",200,"UAH"),offer("Example",200,"UAH"),offer("No discount",800,"UAH"),offer("Other",100,"USD")]},
            {"modules":[{"id":"module-content/list-top-sellers","offers":[offer("Best",400,"UAH")]},
            {"title":"Распродажа издателя","link":{"src":"/browse?tag=Games"}},
            {"title":"Распродажа","link":{"src":"https://example.com"}}]}
        ]}}}});
        let mut page = Storefront {
            region: Region::test_market("ua"),
            ..Default::default()
        };
        page.epic_promos(&data, &HashMap::from([("example".to_string(), 8)]));
        assert_eq!(page.epic_sales.len(), 3);
        assert_eq!(
            page.epic_sales.iter().filter(|e| e.offer.sale > 0).count(),
            2
        );
        assert_eq!(page.epic_sales[2].offer.name, "No discount");
        assert_eq!(page.epic_sales[0].offer.name, "Best");
        assert_eq!(page.epic_sales[1].offer.sale, 75);
        assert_eq!(page.epic_original["example"], "8 ₴");
        assert_eq!(page.epic_sales[1].score, 8);
        assert_eq!(page.epic_sales[1].slug, "some-game");
        assert_eq!(page.epic_sales[1].epic_items, ["ns:base-game"]);
        assert_eq!(page.events.len(), 1);
        assert_eq!(
            page.events[0].1,
            "https://store.epicgames.com/ru/browse?tag=Games"
        );
    }

    #[test]
    fn faster_store_is_browsable_while_the_other_catalog_is_loading() {
        let region = Region::test_market("us");
        let steam = || {
            Box::new(Storefront {
                region,
                offers: vec![Offer {
                    id: 17,
                    sale: 0,
                    name: "One".into(),
                    cost: "$9".into(),
                    epic: false,
                    tags: vec![],
                    intro: String::new(),
                    cover: "custom",
                    poster: None,
                }],
                ..Default::default()
            })
        };
        let epic = || {
            CatalogUpdate::Epic(Some(json!({"data":{"Storefront":{
            "storefrontModulesPaginated":{"modules":[{"id":"games-on-sale","offers":[{"offer":{
                "id":"different","title":"Two","status":"ACTIVE","offerType":"BASE_GAME",
                "price":{"totalPrice":{"originalPrice":800,"discountPrice":800,"currencyCode":"USD","fmtPrice":{"discountPrice":"$8"}}},
                "keyImages":[{"type":"OfferImageWide","url":"https://cdn1.epicgames.com/test.jpg"}]
            }}]}]}}}})))
        };
        for (first, updates) in [
            (
                (0, 1),
                vec![
                    epic(),
                    CatalogUpdate::Featured(steam()),
                    CatalogUpdate::Steam(steam()),
                ],
            ),
            (
                (1, 0),
                vec![
                    CatalogUpdate::Featured(steam()),
                    epic(),
                    CatalogUpdate::Steam(steam()),
                ],
            ),
            ((1, 0), vec![CatalogUpdate::Steam(steam()), epic()]),
        ] {
            let frames = std::cell::RefCell::new(Vec::new());
            let page = merge_catalog(region, &HashMap::new(), &[], updates, |p| {
                assert!(!p.complete);
                frames
                    .borrow_mut()
                    .push((p.listings().count(), p.epic_sales.len()));
            });
            assert_eq!(frames.borrow()[0], first);
            assert_eq!(page.listings().count(), 1);
            assert_eq!(page.epic_sales.len(), 1);
        }
        let page = merge_catalog(
            region,
            &HashMap::new(),
            &[],
            [
                CatalogUpdate::SteamGifts(Default::default()),
                CatalogUpdate::EpicGifts(Vec::new(), None),
                CatalogUpdate::Epic(None),
                CatalogUpdate::Steam(steam()),
            ],
            |_| panic!("empty storefront"),
        );
        assert_eq!(page.listings().count(), 1);
    }

    #[test]
    fn giveaways_can_arrive_first_and_survive_replaced_or_unavailable_catalogs() {
        let region = Region::test_market("us");
        let ends = now() + 3600;
        let gift = FreeGame {
            epic_items: vec!["ns:example".into()],
            steam: 0,
            ends,
            title: "Test".into(),
            url: "https://store.epicgames.com/ru/p/test".into(),
            image: None,
        };
        let steam = || {
            Box::new(Storefront {
                region,
                gift_terms: [(3, crate::free_license::Offer::FreeGame)].into(),
                ..Default::default()
            })
        };
        let frames = std::cell::Cell::new(0);
        let page = merge_catalog(
            region,
            &HashMap::new(),
            &[],
            [
                CatalogUpdate::EpicGifts(vec![gift], Some((ends + 60, None))),
                CatalogUpdate::Featured(steam()),
                CatalogUpdate::SteamGifts(Default::default()),
                CatalogUpdate::Steam(steam()),
                CatalogUpdate::Epic(None),
            ],
            |p| {
                assert_eq!(p.epic.len(), 1);
                assert_eq!(p.next_offer_change, Some(ends));
                assert!(!p.complete);
                frames.set(frames.get() + 1);
            },
        );
        assert!(frames.get() >= 2);
        assert_eq!(page.epic.len(), 1);
        assert_eq!(page.upcoming, Some((ends + 60, None)));
        assert!(page.gift_terms.contains_key(&3));
    }

    #[test]
    fn epic_tags_do_not_collide_with_steam_and_releases_use_the_right_module() {
        let item = |title: &str| {
            json!({"offer":{
                "id":title,"title":title,"status":"ACTIVE","offerType":"BASE_GAME",
                "tags":[{"id":"1210"},{"id":"1210"},{"id":"9547"},{"id":"1367"}],
                "price":{"totalPrice":{"originalPrice":800,"discountPrice":800,"currencyCode":"USD","fmtPrice":{"discountPrice":"$8"}}},
                "keyImages":[{"type":"OfferImageWide","url":"https://cdn1.epicgames.com/test.jpg"}]
            }})
        };
        let mut game = item("Fortnite");
        game["offer"]["offerType"] = json!("OTHERS");
        game["offer"]["categories"] = json!([{"path":"games/edition/base"}]);
        let mut addon = game.clone();
        addon["offer"]["title"] = json!("Addon");
        addon["offer"]["categories"] = json!([{"path":"addons"}]);
        let data = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
            {"id":"branded-list-new-releases","offers":[item("Fresh")]},
            {"id":"recently-updated","offers":[item("Patch"),game,addon]},
            {"id":"module-content/list-top-sellers","offers":[item("Fresh")]},
            {"id":"module-content/list-coming-soon","offers":[item("Upcoming")]}
        ]}}}});
        let mut page = Storefront {
            region: Region::test_market("us"),
            ..Default::default()
        };
        page.epic_promos(&data, &HashMap::from([("fresh".into(), 3)]));
        assert_eq!(page.epic_sales.len(), 4);
        assert!(page.epic_sales.iter().any(|e| e.offer.name == "Fortnite"));
        assert!(!page.epic_sales.iter().any(|e| e.offer.name == "Addon"));
        assert_eq!(page.epic_sections["fresh"], [Some(0), None, Some(0)]);
        assert_eq!(page.epic_sections["upcoming"], [None, Some(0), None]);
        assert!(!page.epic_sections.contains_key("patch"));
        assert_eq!(page.epic_sales[0].offer.tags, vec![122, 1774]);
        assert_eq!(page.affinity[&1774], 3);
        assert_eq!(page.epic_sales[0].offer.sale, 0);
    }

    #[test]
    fn public_and_private_presence_are_separate_from_missing_data() {
        let mut f = steam_player(&json!({"steamid":"1234","personaname":"Example","personastate":3,"avatarmedium":"https://avatars.steamstatic.com/a.jpg"})).unwrap();
        assert_eq!(f.availability, Availability::Away);
        assert!(f.photo_url.ends_with("a.jpg"));
        f.clear_presence();
        let data = br#"<profile><steamID64>1234</steamID64><steamID><![CDATA[Example]]></steamID><onlineState>in-game</onlineState><privacyState>public</privacyState><stateMessage><![CDATA[In-Game<br/>Deadlock]]></stateMessage><inGameInfo><gameName>Deadlock</gameName><gameLink>https://store.steampowered.com/app/1422450/</gameLink></inGameInfo></profile>"#;
        read_public_profile(&mut f, data).unwrap();
        assert!(f.playing());
        assert_eq!(f.app, 1422450);
        assert_eq!(f.game, "Deadlock");
        f.clear_presence();
        assert!(
            read_public_profile(&mut f, b"<profile><steamID64>99</steamID64></profile>").is_none()
        );
        assert_eq!(f.availability, Availability::Unknown);
        read_public_profile(&mut f,b"<profile><steamID64>1234</steamID64><privacyState>private</privacyState><onlineState>offline</onlineState></profile>").unwrap();
        assert_eq!(f.availability, Availability::Private);
        assert!(!f.playing() && f.game.is_empty());
    }
    #[test]
    fn api_maps_games_and_away_status_independently() {
        let f = steam_player(&json!({"steamid":"345","personaname":"Example","personastate":2,"gameid":"1422450","gameextrainfo":"Deadlock"})).unwrap();
        assert_eq!(f.availability, Availability::Busy);
        assert!(f.playing());
        assert_eq!(f.app, 1422450);
        assert!(steam_player(&json!({"steamid":"bad"})).is_none());
    }
}

pub use collections::more_games;
#[test]
#[ignore = "Live Steam catalogue"]
fn more_pages_are_distinct() {
    let (a, next, _, _) = more_games(Region::default(), 0).unwrap();
    let (b, end, _, _) = more_games(Region::default(), next).unwrap();
    assert!(
        next > 0
            && end > next
            && !a.is_empty()
            && b.iter().any(|o| !a.iter().any(|p| o.id == p.id))
    );
}

#[cfg(test)]
#[test]
#[ignore = "live news endpoints"]
fn library_news_services() {
    let epic = epic_news();
    assert!(!epic.is_empty());
    println!("Epic {}", epic.len());
    for id in [730, 1422450, 252490] {
        let items = news(id);
        println!("Steam {id}: {}", items.len());
        assert!(items.iter().any(|s| s.timestamp > 0 && !s.title.is_empty()));
    }
}
