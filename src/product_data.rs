//! Public Steam product data. No store cookies, launch commands or account identifiers.
pub mod editions;

use crate::{
    art,
    library::{
        self,
        network::{steam_amount, steam_option_price, storefront_get},
        Region,
    },
    native,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::{LazyLock, Mutex},
    thread,
};

pub mod editorial;
pub mod languages;
pub mod related;

const API: &str = "api.steampowered.com";
const STORE: &str = "store.steampowered.com";

#[derive(Clone, Debug, Default)]
pub struct Details {
    pub title: String,
    pub header: String,
    pub summary: String,
    pub description: String,
    pub paragraphs: std::sync::Arc<Vec<crate::article_data::Paragraph>>,
    pub notices: Vec<(&'static str, String)>,
    pub audio: Vec<String>,
    pub developer: String,
    pub publisher: String,
    pub release: String,
    pub minimum: String,
    pub recommended: String,
    pub price: String,
    pub editions: Vec<editions::Edition>,
    pub steam_free: Option<crate::free_license::Offer>,
    pub steam_quote_rejected: bool,
    pub epic_price: Option<String>,
    pub epic_facts: Option<crate::epic_product::Facts>,
    pub epic_expires: Option<i64>,
    pub epic_quote_rejected: bool,
    pub epic_preview: bool,
    pub tags: Vec<String>,
    pub language_matrix: Vec<languages::Language>,
    pub tag_ids: Vec<u32>,
    pub editorial: editorial::Story,
    pub related: related::Related,
    pub genres: Vec<String>,
    pub features: Vec<String>,
    pub languages: Vec<String>,
    pub players: Option<u64>,
    pub controller: Option<String>,
    pub gamepad: Option<bool>,
    pub reviews: Option<Review>,
    pub recent: Option<Review>,
    pub local_reviews: Option<Review>,
    pub preview_comments: Vec<crate::reviews::Review>,
    pub steamdb_rating: Option<f64>,
    pub historical_low: Option<String>,
    pub discounts: Vec<PriceChange>,
    pub media: Vec<Media>,
    pub dlc: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Review {
    pub label: String,
    pub total: u64,
    pub positive: u64,
    pub rating: f64,
}

mod ratings;
#[cfg(test)]
use ratings::{comment, review};
use ratings::{localized_reviews, reviews};

#[derive(Clone, Debug, Default)]
pub struct Media {
    pub title: String,
    pub thumbnail: String,
    pub url: String,
    pub video: bool,
    pub sources: Vec<String>,
}

/// Reuse the launcher's asynchronous asset loader and disk cache.
pub fn picture_key(url: &str) -> &'static str {
    #[cfg(any(test, feature = "previews"))]
    if !url.starts_with("https://") {
        if let Some(key) = ["cyberpunk-shot0", "cyberpunk-shot1", "cyberpunk-shot2"]
            .into_iter()
            .find(|k| *k == url)
        {
            return key;
        }
        static NAMES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
            crate::fixtures::library()
                .into_iter()
                .map(|g| g.key)
                .collect()
        });
        return NAMES
            .iter()
            .copied()
            .find(|name| *name == url)
            .unwrap_or("custom");
    }
    static KEYS: LazyLock<Mutex<HashMap<String, &'static str>>> = LazyLock::new(Default::default);
    let Ok(mut keys) = KEYS.lock() else {
        return "custom";
    };
    if let Some(key) = keys.get(url) {
        return key;
    }
    if !valid_link(url, false) {
        return "custom";
    }
    let key = art::remote(
        format!("product-art-{url}"),
        [String::new(), url.into(), String::new()],
    );
    keys.insert(url.to_owned(), key);
    key
}

fn valid_link(value: &str, video: bool) -> bool {
    if value.len() > 2048
        || !value.starts_with("https://")
        || value.contains(['\\', '\r', '\n', '\0'])
    {
        return false;
    }
    let Ok(uri) = url::Url::parse(value) else {
        return false;
    };
    let Some(host) = uri.host_str() else {
        return false;
    };
    if !uri.username().is_empty() || uri.password().is_some() || uri.port().is_some() {
        return false;
    }
    if video {
        return host.ends_with(".steamstatic.com")
            || host.ends_with(".steamcontent.com")
            || host.ends_with(".steampowered.com")
            || host == "steamcdn-a.akamaihd.net";
    }
    matches!(
        host,
        "shared.akamai.steamstatic.com"
            | "shared.fastly.steamstatic.com"
            | "shared.cloudflare.steamstatic.com"
            | "cdn.akamai.steamstatic.com"
            | "cdn1.epicgames.com"
            | "cdn2.unrealengine.com"
            | "media-cdn.epicgames.com"
    )
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default().trim()
}
fn rows(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

pub(crate) fn plain(v: &Value) -> String {
    let mut tag = false;
    let clean: String = text(v)
        .chars()
        .filter_map(|ch| match ch {
            '<' => {
                tag = true;
                Some(' ')
            }
            '>' if tag => {
                tag = false;
                Some(' ')
            }
            _ if tag => None,
            _ => Some(ch),
        })
        .collect();
    clean
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn image(url: &str) -> String {
    if valid_link(url, false) {
        url.into()
    } else {
        String::new()
    }
}
fn asset(path: &str) -> String {
    if !path.starts_with("steam/apps/") || path.contains("..") {
        return String::new();
    }
    image(&format!(
        "https://shared.fastly.steamstatic.com/store_item_assets/{path}"
    ))
}

fn trailer_image(video: &Value, size: &str) -> String {
    let path = text(&video[size]);
    if path.is_empty() || path.starts_with('/') || path.contains([':', '\\', '?', '#']) {
        return String::new();
    }
    // Keep the version supplied by Steam so a re-cut trailer can replace
    // its old poster in the disk cache even if its file name didn't change.
    let format = text(&video["trailer_url_format"]);
    let base = "steam/apps/${FILENAME}";
    let suffix = format
        .strip_prefix(base)
        .filter(|s| s.starts_with("?t=") && s[3..].bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or_default();
    asset(&format!("steam/apps/{path}{suffix}"))
}

fn media(game: &Value, browse: &Value) -> Vec<Media> {
    let mut result = Vec::<Media>::new();
    let mut trailers = HashMap::<String, usize>::new();
    for video in rows(&game["movies"])
        .chain(rows(&browse["trailers"]["highlights"]).filter(|v| v["all_ages"] == true))
        .chain(rows(&browse["trailers"]["other_trailers"]).filter(|v| v["all_ages"] == true))
    {
        let mut sources = Vec::new();
        let mut add = |uri: &str| {
            if valid_link(uri, true) && !sources.iter().any(|v| v == uri) {
                sources.push(uri.to_owned());
            }
        };
        for key in ["max", "480"] {
            add(text(&video["mp4"][key]))
        }
        for encoding in ["hls_h264", "dash_h264", "dash_av1"] {
            add(text(&video[encoding]));
            if let Some(path) = rows(&video["adaptive_trailers"])
                .find(|t| t["encoding"] == encoding)
                .map(|t| text(&t["cdn_path"]))
                .filter(|p| !p.is_empty() && !p.contains(".."))
            {
                add(&format!(
                    "https://video.fastly.steamstatic.com/store_trailers/{path}"
                ));
            }
        }
        for key in ["max", "480"] {
            add(text(&video["webm"][key]))
        }
        let Some(url) = sources.first().cloned() else {
            continue;
        };
        // appdetails carries only a small thumbnail. StoreBrowse supplies
        // the original poster for the same movie on a different CDN.
        let Ok(uri) = url::Url::parse(&url) else {
            continue;
        };
        let full = trailer_image(video, "screenshot_full");
        if let Some(&index) = trailers.get(uri.path()) {
            if !full.is_empty() {
                result[index].thumbnail = full;
            }
            continue;
        }
        if result.len() >= 32 {
            continue;
        }
        trailers.insert(uri.path().to_owned(), result.len());
        let thumbnail = if !full.is_empty() {
            full
        } else if video["screenshot_medium"].is_string() {
            trailer_image(video, "screenshot_medium")
        } else {
            image(text(&video["thumbnail"]))
        };
        let name = video.get("name").unwrap_or(&video["trailer_name"]);
        result.push(Media {
            title: plain(name),
            url,
            thumbnail,
            video: true,
            sources,
        });
    }
    let videos = result.len();
    let mut seen = HashSet::new();
    let mut screenshots = rows(&game["screenshots"])
        .map(|shot| {
            (
                image(text(&shot["path_full"])),
                image(text(&shot["path_thumbnail"])),
            )
        })
        .filter(|(full, _)| !full.is_empty())
        .peekable();
    let missing = screenshots.peek().is_none();
    let fallback = rows(&browse["screenshots"]["all_ages_screenshots"])
        .map(|shot| (asset(text(&shot["filename"])), String::new()));
    for (url, thumbnail) in screenshots.chain(fallback.filter(|_| missing)) {
        if url.is_empty() || !seen.insert(url.clone()) {
            continue;
        }
        result.push(Media {
            title: format!("Скриншот {}", result.len() - videos + 1),
            thumbnail: if thumbnail.is_empty() {
                url.clone()
            } else {
                thumbnail
            },
            url,
            ..Default::default()
        });
        if result.len() == 96 {
            break;
        }
    }
    result
}

fn service_path(method: &str, request: &Value) -> String {
    let input =
        url::form_urlencoded::byte_serialize(request.to_string().as_bytes()).collect::<String>();
    format!("/{method}/v1/?input_json={input}")
}

fn browse(app: u32, cc: &str) -> Option<Value> {
    let request = json!({"ids":[{"appid":app}],
        "context":{"language":"russian","country_code":cc.to_ascii_uppercase()},
        "data_request":{"include_assets":true,"include_supported_languages":true,"include_basic_info":true,"include_tag_count":15,
          "include_release":true,"include_all_purchase_options":true,"include_screenshots":true,"include_trailers":true,"include_reviews":true}});
    let data = storefront_get(API, &service_path("IStoreBrowseService/GetItems", &request))?;
    browse_item(app, data)
}

// Validate the two independent responses before publishing either of them.
// A failed, stale or mismatched document must not invalidate its good sibling.
fn browse_item(app: u32, mut data: Value) -> Option<Value> {
    let item = data
        .get_mut("response")?
        .get_mut("store_items")?
        .get_mut(0)?
        .take();
    (item["appid"] == app
        && item["id"] == app
        && item["item_type"] == 0
        && item["success"] == 1
        && item["visible"] == true)
        .then_some(item)
}

fn app_data(app: u32, doc: &Value) -> Option<&Value> {
    let entry = &doc[app.to_string()];
    let data = &entry["data"];
    (entry["success"] == true && data["steam_appid"] == app).then_some(data)
}

// A warm Russian dictionary can populate chips on the first frame. Only
// the statistics worker may do I/O to populate it or retry after a failure.
static TAG_NAMES: std::sync::OnceLock<HashMap<u32, String>> = std::sync::OnceLock::new();

fn known_tags(ids: &[u32]) -> Vec<String> {
    let Some(names) = TAG_NAMES.get() else {
        return vec![];
    };
    ids.iter().filter_map(|id| names.get(id).cloned()).collect()
}

fn tags(ids: &[u32]) -> Vec<String> {
    if ids.is_empty() {
        return vec![];
    }
    if TAG_NAMES.get().is_none() {
        let Some(list) = storefront_get(API, "/IStoreService/GetTagList/v1/?language=russian")
        else {
            return vec![];
        };
        let names = rows(&list["response"]["tags"])
            .filter_map(|v| {
                Some((
                    u32::try_from(v["tagid"].as_u64()?).ok()?,
                    text(&v["name"]).to_owned(),
                ))
            })
            .filter(|(_, name)| !name.is_empty())
            .collect::<HashMap<_, _>>();
        if !names.is_empty() {
            let _ = TAG_NAMES.set(names);
        }
    }
    known_tags(ids)
}

fn api_response(path: &str) -> Option<Value> {
    let data = native::fetch(API, path, false)?;
    Some(
        serde_json::from_slice::<Value>(&data)
            .ok()?
            .get_mut("response")?
            .take(),
    )
}

pub fn current_players(app: u32) -> Option<u64> {
    if app == 0 {
        return None;
    }
    let response = api_response(&format!(
        "/ISteamUserStats/GetNumberOfCurrentPlayers/v1/?appid={app}"
    ))?;
    if response["result"] != 1 {
        return None;
    }
    response["player_count"].as_u64()
}

// Published formula at https://steamdb.info/blog/steamdb-rating/.
// Steam's sample may differ from SteamDB's, so the UI labels this an estimate.
fn adjusted_score(r: &Review) -> f64 {
    let share = r.positive as f64 / r.total as f64;
    100. * (share - (share - 0.5) * 2f64.powf(-(r.total as f64 + 1.).log10()))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Quote {
    pub time: u64,
    pub price: u64,
    pub label: String,
    pub sale: u64,
}

#[derive(Clone, Debug)]
pub struct PriceChange {
    pub date: String,
    pub label: String,
    pub ratio: f32,
    pub low: bool,
}
impl Details {
    pub(crate) fn current_epic_price(&self) -> Option<&str> {
        if self.epic_quote_rejected
            || self
                .epic_expires
                .is_some_and(|end| end <= library::now() as i64)
        {
            return None;
        }
        self.epic_price.as_deref()
    }
    pub(crate) fn summarize_prices(&mut self, list: &[Quote]) {
        self.historical_low = None;
        self.discounts.clear();
        if list.len() < 2 {
            return;
        }
        let Some(lowest) = list.iter().min_by_key(|q| q.price) else {
            return;
        };
        let peak = list.iter().map(|q| q.price).max().unwrap_or(1).max(1);
        self.historical_low = Some(lowest.label.clone());
        self.discounts = list
            .iter()
            .rev()
            .take(4)
            .filter_map(|q| {
                let at = jiff::Timestamp::from_second(q.time.try_into().ok()?)
                    .ok()?
                    .to_zoned(jiff::tz::TimeZone::system());
                Some(PriceChange {
                    date: at.strftime("%d.%m.%Y").to_string(),
                    label: q.display(),
                    ratio: q.price as f32 / peak as f32,
                    low: q.price == lowest.price,
                })
            })
            .collect();
    }
}
impl Quote {
    fn display(&self) -> String {
        if self.sale > 0 {
            format!("-{}%   ·   {}", self.sale, self.label)
        } else {
            self.label.clone()
        }
    }
    fn same(&self, other: &Self) -> bool {
        self.price == other.price && self.sale == other.sale
    }
}

// Only observations for this app, store region and exact currency can be compared.
pub(crate) fn history(path: &Path, quote: Quote, details: &mut Details) {
    use std::io::{Read, Write};
    static WRITE: Mutex<()> = Mutex::new(());
    let Ok(_lock) = WRITE.lock() else { return };
    let mut list: Vec<Quote> = fs::File::open(path)
        .ok()
        .and_then(|f| serde_json::from_reader(f.take(1024 * 1024)).ok())
        .unwrap_or_default();
    list.retain(|q| {
        q.time <= quote.time
            && q.time > 0
            && !q.label.trim().is_empty()
            && q.label.len() <= 100
            && !q.label.chars().any(char::is_control)
            && q.sale <= 100
    });
    list.sort_by_key(|q| q.time);
    list.dedup_by(|a, b| a.same(b));
    if !list.last().is_some_and(|last| last.same(&quote)) {
        list.push(quote);
        if let Some(dir) = path.parent() {
            if fs::create_dir_all(dir).is_ok() {
                if let Ok(mut temp) = tempfile::NamedTempFile::new_in(dir) {
                    if serde_json::to_writer(&mut temp, &list).is_ok() && temp.flush().is_ok() {
                        let _ = temp.persist(path);
                    }
                }
            }
        }
    }
    details.summarize_prices(&list);
}

impl Details {
    pub(crate) fn has_steam_quote(&self) -> bool {
        !self.price.is_empty() || self.steam_free.is_some() || self.steam_quote_rejected
    }

    pub(crate) fn merge_steam_quote(&mut self, old: Option<&Self>, now: u64) {
        if let Some(old) = old.filter(|_| !self.has_steam_quote()) {
            self.price.clone_from(&old.price);
            self.steam_free = old.steam_free;
            self.steam_quote_rejected = old.steam_quote_rejected;
        }
        if crate::product::paid_label(&self.price) {
            self.steam_free = None;
            self.steam_quote_rejected = false;
        } else if !self.steam_quote_rejected && self.steam_free.is_some_and(|o| o.live(now)) {
            self.price = "Бесплатно".into();
        } else if self.has_steam_quote() {
            self.price.clear();
            self.steam_free = None;
            self.steam_quote_rejected = true;
        }
    }
}

fn fill_price(app: u32, game: &Value, browse: &Value, cc: &str, details: &mut Details, save: bool) {
    let price = &game["price_overview"];
    let (amount, unit, label, sale) = if price.is_object() {
        let unit = text(&price["currency"]);
        let amount = &price["final"];
        let sale = number(&price["discount_percent"]).unwrap_or_default();
        let Some(label) = steam_amount(cc, amount, unit, text(&price["final_formatted"]))
            .filter(|cost| crate::product::paid_label(cost))
        else {
            return;
        };
        (amount, unit, label, sale)
    } else {
        // StoreBrowse must apply the catalog's expiry, bundle and disclosure
        // rules even when the appdetails endpoint is unavailable.
        if browse["is_free"] == true {
            return;
        }
        let opt = &browse["best_purchase_option"];
        let Some((label, sale)) = steam_option_price(cc, opt) else {
            return;
        };
        (
            &opt["final_price_in_cents"],
            text(&opt["currency_code"]),
            label,
            u64::from(sale),
        )
    };
    let Some(price) = number(amount) else { return };
    if price == 0 || sale >= 100 {
        return;
    }
    let quote = Quote {
        time: library::now(),
        price,
        label,
        sale,
    };
    details.price = quote.display();
    if save {
        save_quote(app, cc, unit, quote, details);
    }
}

fn save_quote(app: u32, cc: &str, unit: &str, quote: Quote, details: &mut Details) {
    if unit.len() == 3
        && unit.bytes().all(|c| c.is_ascii_uppercase())
        && cc.len() == 2
        && cc.bytes().all(|c| c.is_ascii_alphabetic())
    {
        let file = library::data_path()
            .join("steam-prices")
            .join(format!("{app}-{cc}-{unit}.json"));
        history(&file, quote, details);
    }
}
fn controller(game: &Value, browse: &Value) -> Option<String> {
    let category = |id: u64| {
        rows(&game["categories"]).any(|v| number(&v["id"]) == Some(id))
            || rows(&browse["categories"]["controller_categoryids"]).any(|v| number(v) == Some(id))
    };
    match text(&game["controller_support"]) {
        "full" => Some("Полная поддержка".into()),
        "partial" => Some("Частичная поддержка".into()),
        _ if category(28) => Some("Полная поддержка".into()),
        _ if category(18) => Some("Частичная поддержка".into()),
        _ => None,
    }
}
fn pad_status(data: &Value, supported: bool) -> Option<bool> {
    if supported {
        Some(true)
    } else if data["categories"]
        .as_array()
        .is_some_and(|v| !v.is_empty() && v.iter().all(|c| number(&c["id"]).is_some()))
        && data["type"] == "game"
        && data["controller_support"].is_null()
    {
        Some(false)
    } else {
        None
    }
}
pub fn gamepad_support(app: u32, region: Region) -> Option<bool> {
    if app == 0 || !region.includes(crate::model::Store::Steam) {
        return None;
    }
    let cc = region.steam();
    let doc = storefront_get(
        STORE,
        &format!("/api/appdetails?appids={app}&cc={cc}&l=russian&filters=basic,categories"),
    )?;
    let data = app_data(app, &doc)?;
    pad_status(data, controller(data, &Value::Null).is_some())
}

fn language_lists(source: &str) -> (Vec<String>, Vec<String>) {
    let mut languages = Vec::new();
    let mut audio = Vec::new();
    // Steam appends an asterisk legend after a line break. The marker may be
    // inside a strong element, and is only authoritative on this edition.
    let stop = source
        .to_ascii_lowercase()
        .find("<br")
        .unwrap_or(source.len());
    let list = plain(&Value::String(source[..stop].to_owned()));
    for piece in list.split(',').take(128) {
        let name = piece.split('*').next().unwrap_or("").trim();
        if name.is_empty() || name.len() > 180 || languages.iter().any(|l| l == name) {
            continue;
        }
        languages.push(name.to_owned());
        if piece.contains('*') {
            audio.push(name.to_owned());
        }
    }
    (languages, audio)
}

fn requirements(value: &Value) -> String {
    let source = text(value);
    if !source.contains("<li") {
        return plain(value);
    }
    source
        .split("<li")
        .skip(1)
        .take(32)
        .filter_map(|s| s.split_once('>'))
        .map(|(_, body)| {
            plain(&Value::String(
                body.split("</li>").next().unwrap_or("").into(),
            ))
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
fn steam_notices(game: &Value) -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();
    for (name, key) in [
        ("Аккаунт для версии Steam", "ext_user_account_notice"),
        ("Защита версии Steam", "drm_notice"),
    ] {
        let text = plain(&game[key]);
        if !text.is_empty() && text.len() <= 1600 {
            facts.push((name, text));
        }
    }
    if game["platforms"]["windows"] == false {
        facts.push((
            "Совместимость",
            "В Steam не заявлена поддержка Windows.".to_owned(),
        ));
    }
    facts
}
fn labels(values: &Value) -> Vec<String> {
    rows(values)
        .map(|v| plain(&v["description"]))
        .filter(|n| !n.is_empty())
        .collect()
}

// Only fields safe to display while the other endpoint is pending. No
// purchase options, profile data, price history or additional requests.
fn presentation(app: u32, game: &Value, browse: &Value) -> Option<Details> {
    if game.get("steam_appid").is_some_and(|id| *id != app)
        || browse.get("appid").is_some_and(|id| *id != app)
    {
        return None;
    }
    let title = [&game["name"], &browse["name"]]
        .into_iter()
        .map(plain)
        .find(|name| !name.is_empty())?;
    let basic = &browse["basic_info"];
    let credits = |field: &str| {
        let mut names = rows(&game[field])
            .map(plain)
            .filter(|n| !n.is_empty())
            .collect::<Vec<_>>();
        if names.is_empty() {
            names = rows(&basic[field])
                .map(|v| plain(&v["name"]))
                .filter(|n| !n.is_empty())
                .collect();
        }
        names.join(", ")
    };
    let raw = game
        .get("about_the_game")
        .filter(|s| !text(s).is_empty())
        .unwrap_or(&game["detailed_description"]);
    let tag_ids = rows(&browse["tagids"])
        .filter_map(|v| u32::try_from(v.as_u64()?).ok())
        .take(32)
        .collect::<Vec<_>>();
    let mut details = Details {
        title,
        tags: known_tags(&tag_ids),
        tag_ids,
        editorial: editorial::parse(game),
        developer: credits("developers"),
        publisher: credits("publishers"),
        release: plain(&game["release_date"]["date"]),
        summary: [&game["short_description"], &basic["short_description"]]
            .into_iter()
            .map(plain)
            .find(|s| !s.is_empty())
            .unwrap_or_default(),
        description: plain(raw),
        paragraphs: crate::article_data::paragraphs(text(raw))
            .unwrap_or_default()
            .into(),
        header: image(text(&game["header_image"])),
        media: media(game, browse),
        genres: labels(&game["genres"]),
        ..Default::default()
    };
    if details.header.is_empty() {
        let a = &browse["assets"];
        if !text(&a["header"]).is_empty() {
            details.header =
                asset(&text(&a["asset_url_format"]).replace("${FILENAME}", text(&a["header"])));
        }
    }
    if details.release.is_empty() {
        if let Some(stamp) = browse["release"]["steam_release_date"]
            .as_i64()
            .filter(|n| *n > 0)
            .and_then(|n| jiff::Timestamp::from_second(n).ok())
        {
            details.release = stamp.strftime("%d.%m.%Y").to_string();
        }
    }
    Some(details)
}

fn parse(app: u32, game: &Value, browse: &Value, cc: &str, save: bool) -> Option<Details> {
    let page = presentation(app, game, browse)?;
    if let Some(hash) = browse["assets"]["community_icon"].as_str() {
        art::remember_steam_icon(app, hash);
    }
    let (languages, audio) = language_lists(text(&game["supported_languages"]));
    let controller = controller(game, browse);
    let now = library::now();
    let mut details = Details {
        editions: editions::collect(app, game, browse, cc, now),
        language_matrix: languages::parse(browse),
        related: related::parse(app, game, browse, cc),
        dlc: crate::extras::ids(app, game),
        notices: steam_notices(game),
        audio,
        minimum: requirements(&game["pc_requirements"]["minimum"]),
        recommended: requirements(&game["pc_requirements"]["recommended"]),
        languages,
        gamepad: pad_status(game, controller.is_some()),
        controller,
        features: labels(&game["categories"]),
        steam_free: crate::free_license::offer(browse, app, now),
        ..page
    };
    if details.steam_free.is_some() {
        details.price = "Бесплатно".into();
        if let Some(crate::free_license::Offer::Giveaway { package, .. }) =
            details.steam_free.filter(|_| save)
        {
            if let Some(option) = std::iter::once(&browse["best_purchase_option"])
                .chain(rows(&browse["purchase_options"]))
                .find(|o| number(&o["packageid"]) == Some(package as u64))
            {
                let quote = Quote {
                    time: now,
                    price: 0,
                    label: "Бесплатно".into(),
                    sale: 100,
                };
                save_quote(app, cc, text(&option["currency_code"]), quote, &mut details);
            }
        }
    } else {
        fill_price(app, game, browse, cc, &mut details, save);
        details.steam_quote_rejected =
            details.price.is_empty() && crate::free_license::rejected_free_quote(game, browse);
    }
    Some(details)
}

fn preview(app: u32, game: &Value, item: &Value) -> Option<Details> {
    presentation(app, game, item).filter(|data| {
        !data.media.is_empty()
            || !data.editorial.0.is_empty()
            || !data.description.is_empty()
            || !data.summary.is_empty()
            || !data.header.is_empty()
    })
}

pub(crate) fn fetch_page(
    app: u32,
    region: Region,
    first: Option<tokio::sync::oneshot::Sender<Details>>,
) -> Option<Details> {
    if app == 0 || !region.includes(crate::model::Store::Steam) {
        return None;
    }
    let cc = region.steam();
    let first = Mutex::new(first);
    let publish = |game: &Value, item: &Value| {
        let Ok(mut first) = first.lock() else { return };
        if first.as_ref().is_some_and(|send| !send.is_closed()) {
            if let Some(page) = preview(app, game, item) {
                if let Some(send) = first.take() {
                    let _ = send.send(page);
                }
            }
        }
    };
    thread::scope(|s| {
        let extra = s.spawn(|| {
            let item = browse(app, cc).unwrap_or_default();
            publish(&Value::Null, &item);
            item
        });
        let doc = storefront_get(
            STORE,
            &format!("/api/appdetails?appids={app}&cc={cc}&l=russian"),
        )
        .unwrap_or_default();
        let data = app_data(app, &doc).unwrap_or(&Value::Null);
        publish(data, &Value::Null);
        let item = extra.join().unwrap_or_default();
        parse(app, data, &item, cc, !cfg!(any(test, feature = "previews")))
    })
}

/// Optional responses never carry product identity, gallery or purchase data.
#[derive(Default)]
pub(crate) struct Statistics {
    players: Option<u64>,
    reviews: Option<Review>,
    recent: Option<Review>,
    local_reviews: Option<Review>,
    comments: Vec<crate::reviews::Review>,
    tags: Vec<String>,
}

impl Statistics {
    pub(crate) fn fetch(app: u32, tag_ids: &[u32]) -> Self {
        thread::scope(|s| {
            let players = s.spawn(|| current_players(app));
            let overall = s.spawn(|| reviews(app, false));
            let recent = s.spawn(|| reviews(app, true));
            let local = s.spawn(|| localized_reviews(app));
            let tags = tags(tag_ids);
            let (local_reviews, comments) = local.join().unwrap_or_default();
            Self {
                players: players.join().unwrap_or_default(),
                reviews: overall.join().unwrap_or_default(),
                recent: recent.join().unwrap_or_default(),
                local_reviews,
                comments,
                tags,
            }
        })
    }

    pub(crate) fn apply(self, details: &mut Details) {
        if self.reviews.is_some() {
            details.steamdb_rating = self.reviews.as_ref().map(adjusted_score);
            details.reviews = self.reviews;
        }
        if self.local_reviews.is_some() || !self.comments.is_empty() {
            details.local_reviews = self.local_reviews;
            details.preview_comments = self.comments;
        }
        details.players = self.players.or(details.players);
        if self.recent.is_some() {
            details.recent = self.recent;
        }
        if !self.tags.is_empty() {
            details.tags = self.tags;
        }
    }
}

#[cfg(any(test, feature = "previews"))]
pub fn fetch(app: u32, region: Region) -> Option<Details> {
    let mut page = fetch_page(app, region, None)?;
    Statistics::fetch(app, &page.tag_ids).apply(&mut page);
    Some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_editions_keep_order_upgrades_and_unique_regional_links() {
        let game = json!({"steam_appid":1716740,"name":"Starfield",
            "price_overview":{"currency":"UAH","final":74900,"final_formatted":"749₴"},
            "package_groups":[{"subs":[{"packageid":614726,"option_text":"Starfield - 749₴",
                "price_in_cents_with_discount":74900}]}]});
        let base = json!({"packageid":614726,"purchase_option_name":"Starfield",
            "final_price_in_cents":"74900","formatted_final_price":"749,00₴",
            "original_price_in_cents":"149900","formatted_original_price":"1 499,00₴",
            "discount_pct":50});
        let item = json!({"appid":1716740,"visible":true,"best_purchase_option":base,
            "purchase_options":[base,
                {"packageid":882249,"purchase_option_name":"Starfield Digital Premium Edition",
                    "final_price_in_cents":"104900","formatted_final_price":"1 049,00₴"},
                {"packageid":863878,"purchase_option_name":"Starfield Digital Premium Edition Upgrade",
                    "final_price_in_cents":"44900","formatted_final_price":"449,00₴","included_game_count":0}]});
        let details = parse(1716740, &game, &item, "ua", false).unwrap();
        let options = &details.editions;
        assert_eq!(options.len(), 3);
        assert_eq!(options[0].price, "749 ₴");
        assert_eq!(options[0].discount, 50);
        assert_eq!(options[0].original.as_deref(), Some("1499 ₴"));
        assert_eq!(options[1].package, 882249);
        assert!(options[2].title.ends_with("Upgrade"));
        assert_eq!(
            options[2].url(1716740, "ua", 1).as_deref(),
            Some("https://store.steampowered.com/sub/863878/?cc=ua&l=russian")
        );
    }

    #[test]
    fn product_fallback_respects_storebrowse_discount_rules() {
        let mut item = json!({"appid":42,"name":"Orbit","best_purchase_option":{
            "currency_code":"USD","final_price_in_cents":"500","formatted_final_price":"$5",
            "discount_pct":20,"combined_discount_pct":35}});
        let details = |row: &Value| parse(42, &Value::Null, row, "us", false).unwrap();
        assert_eq!(details(&item).price, "-35%   ·   $5");
        item["best_purchase_option"]["hide_discount_pct_for_compliance"] = json!(true);
        assert_eq!(details(&item).price, "$5");
        item["best_purchase_option"]["active_discounts"] = json!([{"discount_end_date":1}]);
        let expired = details(&item);
        assert!(expired.price.is_empty() && expired.steam_quote_rejected);
        item["best_purchase_option"]["active_discounts"] = json!([]);
        item["is_free"] = json!(true);
        assert!(details(&item).price.is_empty());
    }

    #[test]
    fn a_zero_amount_without_live_grant_terms_is_not_a_free_game() {
        let item = json!({"name":"Example","appid":42,"id":42,"item_type":0,"type":0,
            "success":1,"visible":true,"release":{"steam_release_date":1}});
        let game = json!({"name":"Example","steam_appid":42,"is_free":true,
            "price_overview":{"currency":"USD","final":0,"discount_percent":100}});
        for invalid in [
            json!({"discount_pct":100,"final_price_in_cents":0}),
            json!({"is_free_to_keep":true,"packageid":3,"final_price_in_cents":0,"free_to_keep_ends":1}),
            json!({"is_free_to_keep":true,"packageid":3,"final_price_in_cents":0}),
        ] {
            let mut bad = item.clone();
            bad["best_purchase_option"] = invalid;
            let d = parse(42, &game, &bad, "us", false).unwrap();
            assert!(d.steam_free.is_none() && d.price.is_empty() && d.steam_quote_rejected);
        }
        let mut weekend = item.clone();
        weekend["free_weekend"] = json!({});
        weekend["is_free"] = json!(true);
        let d = parse(42, &game, &weekend, "us", false).unwrap();
        assert!(d.steam_quote_rejected && d.price.is_empty());
        let mut verified = item.clone();
        verified["is_free"] = json!(true);
        let d = parse(42, &Value::Null, &verified, "us", false).unwrap();
        assert_eq!(d.steam_free, Some(crate::free_license::Offer::FreeGame));
        assert_eq!(d.price, "Бесплатно");
        let foreign = json!({"name":"Example","price_overview":{"currency":"USD","final":899}});
        let mut next = parse(42, &foreign, &Value::Null, "ua", false).unwrap();
        next.merge_steam_quote(Some(&d), 90);
        assert!(next.steam_quote_rejected && next.price.is_empty() && next.steam_free.is_none());
        let missing = parse(42, &json!({"name":"Example"}), &Value::Null, "us", false).unwrap();
        assert!(!missing.has_steam_quote());
        let mut prior = Details {
            steam_free: Some(crate::free_license::Offer::Giveaway {
                package: 3,
                ends: 90,
            }),
            price: "Бесплатно".into(),
            ..Default::default()
        };
        let mut next = missing.clone();
        next.merge_steam_quote(Some(&prior), 89);
        assert_eq!(next.steam_free, prior.steam_free);
        prior.merge_steam_quote(None, 90);
        assert!(prior.steam_quote_rejected && prior.price.is_empty() && prior.steam_free.is_none());
    }

    #[test]
    fn steam_description_keeps_sections_and_distinguishes_voice_support() {
        use crate::article_data::Paragraph::*;
        let game = json!({"name":"Example","steam_appid":54,"about_the_game":"<h2>Начало</h2><p>Описание</p><ul><li>Первый</li><li>Второй</li></ul>",
         "supported_languages":"Английский<strong>*</strong>, Русский, Французский<br><strong>*</strong>озвучка",
         "ext_user_account_notice":"<b>Сервис</b> издателя", "drm_notice":"", "platforms":{"windows":false}});
        let d = parse(54, &game, &Value::Null, "ua", false).unwrap();
        assert_eq!(d.languages, ["Английский", "Русский", "Французский"]);
        assert_eq!(d.audio, ["Английский"]);
        assert!(matches!(
            d.paragraphs.as_slice(),
            [Heading(_), Text(_), Bullet(_), Bullet(_)]
        ));
        assert_eq!(d.notices.len(), 2);
        assert_eq!(d.notices[0].1, "Сервис издателя");
        assert!(steam_notices(&json!({"drm_notice":null,"platforms":{}})).is_empty());
    }
    #[test]
    fn full_poster_upgrades_the_existing_movie_without_changing_playback() {
        let trailer = "https://video.akamai.steamstatic.com/store_trailers/42/v/hls.m3u8?t=1";
        let small = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/7/movie.293x165.jpg";
        let game = json!({"movies":[{"name":"Trailer","hls_h264":trailer,"thumbnail":small}]});
        let mut item = json!({"trailers":{"highlights":[{
            "trailer_name":"Second copy","all_ages":true,
            "adaptive_trailers":[{"encoding":"hls_h264","cdn_path":"42/v/hls.m3u8"}],
            "trailer_url_format":"steam/apps/${FILENAME}?t=81",
            "screenshot_medium":"7/movie.293x165.jpg",
            "screenshot_full":"7/movie_full.jpg"
        }]}});
        let gallery = media(&game, &item);
        assert_eq!(gallery.len(), 1);
        assert_eq!(gallery[0].url, trailer);
        assert_eq!(gallery[0].title, "Trailer");
        assert!(gallery[0].thumbnail.ends_with("/7/movie_full.jpg?t=81"));
        assert_eq!(
            media(&Value::Null, &item)[0].thumbnail,
            gallery[0].thumbnail
        );
        item["trailers"]["highlights"][0]["screenshot_full"] = json!("../bad.jpg");
        assert_eq!(media(&game, &item)[0].thumbnail, small);
        item["trailers"]["highlights"][0]["screenshot_full"] = json!("7/private.jpg");
        item["trailers"]["highlights"][0]["all_ages"] = json!(false);
        assert_eq!(media(&game, &item)[0].thumbnail, small);
    }

    #[test]
    fn steam_documents_reject_failed_or_mismatched_products_independently() {
        let doc = json!({"42":{"success":true,"data":{"steam_appid":42,"name":"Right"}}});
        assert_eq!(app_data(42, &doc).unwrap()["name"], "Right");
        let item = json!({"appid":42,"id":42,"item_type":0,"success":1,"visible":true,
            "name":"Right","basic_info":{"short_description":"Summary"}});
        let browse = |v| browse_item(42, json!({"response":{"store_items":[v]}}));
        let valid = browse(item.clone()).unwrap();
        for bad in [
            json!({"42":{"success":false,"data":{"steam_appid":42,"name":"Wrong"}}}),
            json!({"42":{"success":true,"data":{"steam_appid":74,"name":"Wrong"}}}),
            json!({"42":{"success":true,"data":{"name":"Wrong"}}}),
        ] {
            let game = app_data(42, &bad).unwrap_or(&Value::Null);
            assert!(game.is_null());
            assert_eq!(parse(42, game, &valid, "ua", false).unwrap().title, "Right");
        }
        for (field, value) in [
            ("success", json!(2)),
            ("visible", json!(false)),
            ("item_type", json!(1)),
            ("appid", json!(74)),
            ("id", json!(74)),
        ] {
            let mut bad = item.clone();
            bad[field] = value;
            assert!(browse(bad).is_none());
        }
    }

    #[test]
    fn steam_preview_can_show_summary_before_gallery_and_checkout() {
        let item = json!({"appid":42,"name":"Example","visible":true,"id":42,
            "item_type":0,"success":1,"type":0,"is_free":true,
            "release":{"steam_release_date":1},
            "basic_info":{"short_description":"<b>First</b> response","developers":[{"name":"Team"}]},
            "categories":{"controller_categoryids":[28,55,57]}});
        let initial = preview(42, &Value::Null, &item).unwrap();
        assert_eq!(initial.summary, "First response");
        assert_eq!(initial.developer, "Team");
        assert!(!initial.has_steam_quote() && initial.editions.is_empty());
        assert!(initial.media.is_empty());
        let game = json!({"steam_appid":42,"name":"","short_description":" ","developers":[""]});
        let page = parse(42, &game, &item, "ua", false).unwrap();
        assert_eq!(page.title, initial.title);
        assert_eq!(page.developer, initial.developer);
        assert_eq!(page.summary, initial.summary);
        assert_eq!(page.gamepad, Some(true));
        assert_eq!(page.controller.as_deref(), Some("Полная поддержка"));
        assert_eq!(page.steam_free, Some(crate::free_license::Offer::FreeGame));
        assert!(preview(42, &json!({"name":"Example"}), &Value::Null).is_none());
    }

    #[test]
    fn preview_shows_description_and_gallery_without_publishing_a_quote() {
        let game = json!({"name":"Example","steam_appid":42,
            "about_the_game":"<p>Описание</p>",
            "screenshots":[{"path_full":"https://shared.fastly.steamstatic.com/s.jpg"}],
            "price_overview":{"currency":"UAH","final":41900,"final_formatted":"419₴"}});
        let first = preview(42, &game, &Value::Null).unwrap();
        assert_eq!(first.description, "Описание");
        assert_eq!(first.media.len(), 1);
        assert!(!first.has_steam_quote() && first.editions.is_empty());
        assert!(preview(7, &game, &Value::Null).is_none());
        let mut page = parse(42, &game, &Value::Null, "ua", false).unwrap();
        let price = page.price.clone();
        assert!(!price.is_empty());
        Statistics {
            players: Some(87),
            tags: vec!["Action".into()],
            ..Default::default()
        }
        .apply(&mut page);
        Statistics::default().apply(&mut page);
        assert_eq!(page.players, Some(87));
        assert_eq!(page.tags, ["Action"]);
        assert_eq!(page.price, price);
        assert_eq!(page.media[0].url, first.media[0].url);
    }

    #[test]
    fn current_and_legacy_trailers_keep_quality_fallbacks() {
        let root = "https://video.akamai.steamstatic.com/store_trailers/42";
        let shot = "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/42/s.jpg";
        let hls = format!("{root}/movie.m3u8");
        let game = json!({
            "name":"Test","steam_appid":42,
            "short_description":"A <b>story</b> &amp; a game",
            "movies":[
                {"name":"New","dash_h264":format!("{root}/movie.mpd"),"hls_h264":hls,"thumbnail":shot},
                {"name":"Duplicate","hls_h264":hls},
                {"name":"Old","mp4":{"max":format!("{root}/clip.mp4")},"webm":{"max":format!("{root}/clip.webm")}},
                {"name":"Bad","mp4":{"max":"file:///media.mov"}}],
            "screenshots":[{"path_full":shot},{"path_full":"https://other.invalid/img.jpg"}],
            "price_overview":{"currency":"UAH","final":41900,"discount_percent":70,"final_formatted":"419₴"}
        });
        let result = parse(42, &game, &Value::Null, "ua", false).unwrap();
        assert_eq!(result.summary, "A story & a game");
        assert_eq!(result.media.len(), 3);
        assert_eq!(result.media[0].url, hls);
        assert!(result.media[0].sources[1].ends_with(".mpd"));
        assert!(result.media[1].url.ends_with(".mp4"));
        assert_eq!(result.media[2].thumbnail, shot);
        assert!(result.price.contains("419 ₴"));
        assert!(parse(11, &game, &Value::Null, "ua", false).is_none());
        for url in [
            "https://steamstatic.com.evil.example/a.mp4",
            "https://user@shared.fastly.steamstatic.com/x",
            "https://shared.fastly.steamstatic.com:4444/x",
            "http://video.fastly.steamstatic.com/",
        ] {
            assert!(!valid_link(url, true))
        }
    }

    #[test]
    fn alternate_metadata_does_not_invent_release_or_price() {
        let item = json!({"name":"A Game","appid":18,
            "basic_info":{"developers":[{"name":"Team"}]},
            "best_purchase_option":{"currency_code":"USD","final_price_in_cents":"500","formatted_final_price":"$5"},
            "assets":{"asset_url_format":"steam/apps/18/${FILENAME}?t=1","header":"header.jpg"},
            "trailers":{"highlights":[{"trailer_name":"Video","all_ages":true,"adaptive_trailers":[{"encoding":"hls_h264","cdn_path":"18/v/movie.m3u8"}]}]},
            "screenshots":{"all_ages_screenshots":[{"filename":"steam/apps/18/screen.jpg"}]}
        });
        let details = parse(18, &Value::Null, &item, "ua", false).unwrap();
        assert_eq!(details.developer, "Team");
        assert!(details.header.ends_with("/18/header.jpg?t=1"));
        assert!(details.media[0].url.ends_with("/18/v/movie.m3u8"));
        assert_eq!(details.media.len(), 2);
        assert!(details.price.is_empty() && details.release.is_empty());
        assert!(parse(18, &Value::Null, &Value::Null, "ua", false).is_none());
    }

    #[test]
    fn score_uses_steam_votes_and_shrinks_small_samples() {
        let small = review(&json!({"total_reviews":9,"total_positive":9})).unwrap();
        assert_eq!(small.rating, 100.);
        assert_eq!(adjusted_score(&small), 75.);
        assert!(review(&json!({"total_reviews":0,"total_positive":0})).is_none());
        assert!(review(&json!({"total_reviews":2,"total_positive":3})).is_none());
        assert!(review(&json!({"total_reviews":20})).is_none());
    }

    #[test]
    fn comments_are_localized_bounded_and_plain() {
        let body = "[b]Хорошая игра[/b]\n".repeat(60);
        let mut row = json!({"recommendationid":"53","review":body,"author":{"playtime_at_review":125,"playtime_forever":330},
            "language":"russian","votes_up":6,"timestamp_created":1_700_000_000,"voted_up":false});
        let preview = comment(&row).unwrap();
        assert_eq!(
            (preview.minutes / 60, preview.helpful, preview.recommended),
            (2, 6, false)
        );
        let brief = preview.excerpt();
        assert!(brief.starts_with("Хорошая игра Хорошая игра") && brief.ends_with('…'));
        assert_eq!(preview.text.matches("Хорошая игра").count(), 60);
        row["review"] = json!("Тут [spoiler]секретная концовка[/spoiler]");
        assert!(comment(&row).is_none());
    }
    #[test]
    fn records_real_price_changes_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("42-ua-UAH.json");
        let quote = Quote {
            time: 1_700_000_000,
            price: 20000,
            label: "200 ₴".into(),
            sale: 0,
        };
        let mut details = Details::default();
        for _ in 0..2 {
            history(&file, quote.clone(), &mut details);
        }
        assert!(details.discounts.is_empty() && details.historical_low.is_none());
        history(
            &file,
            Quote {
                time: 1_700_086_400,
                price: 10000,
                label: "100 ₴".into(),
                sale: 50,
            },
            &mut details,
        );
        assert_eq!(details.historical_low.as_deref(), Some("100 ₴"));
        assert_eq!(details.discounts.len(), 2);
        assert!(details.discounts[0].label.contains("-50%"));
        assert!(details.discounts[0].low && !details.discounts[1].low);
        assert_eq!(details.discounts[0].ratio, 0.5);
    }

    // A named record can still be unavailable in the local catalog. Only
    // accept this specific Steam response as a reason to use another fixture.
    fn unavailable_here(id: u32, item: &Value) -> bool {
        item["appid"] == id
            && item["id"] == id
            && item["item_type"] == 0
            && item["success"] == 15
            && item["visible"] == false
            && (item["unvailable_for_country_restriction"] == true
                || item["unavailable_for_country_restriction"] == true)
    }

    #[test]
    fn restricted_steam_title_is_not_a_product_or_an_offer() {
        let id = 1091500;
        let item = json!({"item_type":0,"id":id,"appid":id,"success":15,"visible":false,
            "unvailable_for_country_restriction":true,"name":"Cyberpunk 2077"});
        assert!(unavailable_here(id, &item));
        assert!(!unavailable_here(730, &item));
        assert!(!unavailable_here(id, &Value::Null));
        let doc = json!({"response":{"store_items":[item]}});
        assert!(browse_item(id, doc).is_none());
        let details = json!({"1091500":{"success":false}});
        assert!(app_data(id, &details).is_none());
        assert!(parse(id, &Value::Null, &Value::Null, "ru", false).is_none());
    }

    #[test]
    #[ignore = "explicit public Steam product checks without signing in"]
    fn live_products() {
        let region = Region::default();
        let mut verified = 0;
        for id in [1091500, 730, 1086940, 570, 440] {
            let Some(d) = fetch(id, region) else {
                let request = json!({"ids":[{"appid":id}],"context":{"language":"russian",
                    "country_code":region.steam().to_ascii_uppercase()}});
                let doc =
                    storefront_get(API, &service_path("IStoreBrowseService/GetItems", &request))
                        .expect("Steam availability response");
                assert!(
                    unavailable_here(id, &doc["response"]["store_items"][0]),
                    "missing store metadata for {id}"
                );
                eprintln!("{id}: unavailable in the local catalog");
                continue;
            };
            eprintln!(
                "{id}: media={} tags={} reviews={} online={}",
                d.media.len(),
                d.tags.len(),
                d.reviews.is_some(),
                d.players.is_some()
            );
            assert!(!d.title.is_empty() && !d.media.is_empty() && !d.header.is_empty());
            assert!(d.players.is_some() && d.reviews.is_some() && d.recent.is_some());
            assert!(d
                .media
                .iter()
                .any(|m| !m.video && valid_link(&m.url, false)));
            verified += 1;
            if verified == 3 {
                break;
            }
        }
        assert_eq!(verified, 3, "need three complete Steam products");
    }
}
