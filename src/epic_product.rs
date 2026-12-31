//! Public Epic CMS documents supply gallery and system requirements. Only the
//! regional storefront or the selected account can supply exact offer prices.
use crate::{
    library::{
        self,
        network::{epic_base_game, epic_layout_currency, epic_preorder, modules, storefront_get},
        search, Region,
    },
    model::Store,
    product_data::{Details, Media, Quote},
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{LazyLock, Mutex},
    time::Instant,
};
use tokio::sync::oneshot;
mod addons;
mod facts;
pub(crate) use addons::Addon;
mod prices;

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub platforms: Vec<String>,
    pub account: Option<String>,
    pub age: Option<String>,
    pub editions: Vec<Edition>,
    pub(crate) addons: Vec<Addon>,
    pub(crate) prices: prices::Prices,
}

#[derive(Clone, Debug, Default)]
pub struct Edition {
    pub(crate) id: String,
    pub title: String,
    pub description: String,
    pub slug: String,
    pub current: bool,
}

const LAYOUT: &str = "store-site-backend-static.ak.epicgames.com";
const CMS: &str = "store-content.ak.epicgames.com";
const MEDIA_CDN: &str = "media-cdn.epicgames.com";
const QUICKSILVER: &str = "epic-games-store-cdn.qstv.on.epicgames.com";

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("").trim()
}
fn items(v: &Value) -> impl Iterator<Item = &Value> + Clone {
    v.as_array().into_iter().flatten()
}
fn first<'a>(values: &[&'a str]) -> &'a str {
    values
        .iter()
        .copied()
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default()
}

fn slug_for(slug: &str, title: &str) -> Option<String> {
    if slug.trim().is_empty() {
        return normalized_slug(&search::slug(title)?).map(str::to_owned);
    }
    normalized_slug(slug).map(str::to_owned)
}

pub(crate) fn normalized_slug(raw: &str) -> Option<&str> {
    let value = raw.trim();
    let key = value
        .strip_prefix("/p/")
        .or_else(|| value.strip_prefix("p/"))
        .unwrap_or(value);
    let key = key.strip_suffix('/').unwrap_or(key);
    let key = key.strip_suffix("/home").unwrap_or(key);
    product_slug(key)?;
    Some(key)
}

// Keep malformed nonempty slugs distinct for matching and cache keys.
// Only an absent slug may fall back to a lookup by title.
pub(crate) fn page_key(raw: &str) -> &str {
    normalized_slug(raw).unwrap_or_else(|| raw.trim())
}

// Use the same acceptance rule for the language fallback and the day-long
// document cache. An unrelated page must not prevent a later retry.
pub(crate) fn product_document(v: &Value, product: &str) -> bool {
    (text(&v["_slug"]).is_empty() || v["_slug"] == product)
        && (items(&v["pages"]).any(|p| p["type"] == "productHome" || p["_slug"] == "home")
            || v["data"].as_object().is_some_and(|d| !d.is_empty()))
}

// Epic's /p/game--edition URLs share one CMS document at products/game.
pub(crate) fn product_slug(key: &str) -> Option<&str> {
    if key.is_empty()
        || key.len() > 200
        || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    match key.split_once("--") {
        Some(("", _) | (_, "")) => None,
        Some((base, _)) => Some(base),
        None => Some(key),
    }
}
pub(crate) fn asset(s: &str, video: bool) -> bool {
    if s.len() > 2048 || !s.starts_with("https://") || s.contains(['\\', '\0', '\r', '\n']) {
        return false;
    }
    let Ok(url) = url::Url::parse(s) else {
        return false;
    };
    if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return false;
    }
    let host = url.host_str().unwrap_or_default();
    if video {
        matches!(host, MEDIA_CDN | QUICKSILVER)
            && [".mp4", ".m3u8", ".mpd"]
                .iter()
                .any(|e| url.path().ends_with(e))
    } else {
        matches!(
            host,
            "cdn1.epicgames.com" | "cdn2.unrealengine.com" | MEDIA_CDN
        )
    }
}

#[derive(Default, Clone)]
struct Offer {
    namespace: String,
    id: String,
    title: String,
    developer: String,
    publisher: String,
    summary: String,
    release: String,
    header: String,
    shots: Vec<String>,
    price: Option<RegionalPrice>,
    preorder: bool,
    sale_end: Option<i64>,
}
struct Catalog {
    country: String,
    fetched: Instant,
    incomplete: bool,
    offers: HashMap<String, Offer>,
    addons: Vec<addons::Regional>,
}
impl Catalog {
    fn fresh_for(&self, country: &str) -> bool {
        let ttl = if self.incomplete { 60 } else { 7200 };
        self.country == country && self.fetched.elapsed().as_secs() < ttl
    }
}
#[derive(Default)]
struct CatalogCache {
    current: Mutex<Option<Catalog>>,
    loading: Mutex<()>,
}
static CATALOG: LazyLock<CatalogCache> = LazyLock::new(Default::default);

fn timestamp(v: &Value) -> Option<i64> {
    text(v)
        .parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_second())
}
fn date(v: &str) -> String {
    v.parse::<jiff::Timestamp>()
        .map(|t| t.strftime("%d.%m.%Y").to_string())
        .unwrap_or_default()
}
#[derive(Clone, Debug)]
struct RegionalPrice {
    currency: String,
    original: Option<String>,
    amount: u64,
    label: String,
    sale: u64,
}
impl Offer {
    fn observation(&self, country: &str) -> Option<(String, Quote)> {
        use sha2::{Digest, Sha256};
        let price = self.price.as_ref()?;
        if self.namespace.is_empty()
            || self.id.is_empty()
            || country.len() != 2
            || !country.bytes().all(|b| b.is_ascii_uppercase())
            || self.sale_end.is_some_and(|t| t <= library::now() as i64)
        {
            return None;
        }
        let mut identity = Sha256::new();
        identity.update((self.namespace.len() as u64).to_le_bytes());
        identity.update(&self.namespace);
        identity.update(&self.id);
        let id = identity
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        Some((
            format!("{id}-{country}-{}.json", price.currency),
            Quote {
                time: library::now(),
                price: price.amount,
                label: price.label.clone(),
                sale: price.sale,
            },
        ))
    }
}
// The regional layout can omit one of its display strings. Only render the
// matching positive minor-unit amount, never invert a rounded percentage.
pub(crate) fn layout_amount(price: &Value, field: &str) -> Option<String> {
    let amount = price[field].as_i64().filter(|n| *n > 0)?;
    let formatted = &price["fmtPrice"][field];
    let label = if formatted.is_null() || formatted.as_str().is_some_and(|s| s.trim().is_empty()) {
        let decimals = match &price["currencyInfo"]["decimals"] {
            Value::Null => None,
            n => Some(i32::try_from(n.as_i64()?).ok()?),
        };
        prices::money(amount, decimals, text(&price["currencyCode"]))?
    } else {
        formatted.as_str()?.trim().to_owned()
    };
    (label.len() <= 80
        && !label.chars().any(char::is_control)
        && crate::product::paid_label(&label))
    .then_some(label)
}

fn cost(item: &Value, currency: &str) -> Option<RegionalPrice> {
    let price = &item["price"]["totalPrice"];
    if currency.len() != 3
        || !currency.bytes().all(|b| b.is_ascii_uppercase())
        || text(&price["currencyCode"]) != currency
    {
        return None;
    }
    let amount = price["discountPrice"].as_u64()?;
    let original = price["originalPrice"].as_u64()?;
    // Upcoming games often carry a zero price without the prePurchase flag.
    if amount > original || epic_preorder(item) {
        return None;
    }
    let (label, sale) = if amount == 0 {
        if original > 0 && sale_end(item).is_none() {
            return None;
        }
        ("Бесплатно".to_owned(), if original > 0 { 100 } else { 0 })
    } else {
        let label = layout_amount(price, "discountPrice")?;
        let pct = if original == amount {
            0
        } else {
            (((original - amount) as f64 / original as f64) * 100.)
                .round()
                .clamp(1., 99.) as u64
        };
        (label, pct)
    };
    Some(RegionalPrice {
        original: (sale > 0)
            .then(|| layout_amount(price, "originalPrice"))
            .flatten()
            .filter(|s| s != &label),
        label,
        sale,
        amount,
        currency: currency.into(),
    })
}
pub(crate) fn sale_end(item: &Value) -> Option<i64> {
    items(&item["price"]["lineOffers"])
        .flat_map(|l| items(&l["appliedRules"]))
        .filter_map(|r| timestamp(&r["endDate"]))
        .min()
}

// Missing dates mean an open interval. An invalid date cannot establish one.
pub(crate) fn offer_deadline(row: &Value, now: i64) -> Option<Option<i64>> {
    if !row["effectiveDate"].is_null() && timestamp(&row["effectiveDate"])? > now {
        return None;
    }
    let expires = if row["expiryDate"].is_null() {
        None
    } else {
        Some(timestamp(&row["expiryDate"])?)
    };
    let end = expires.into_iter().chain(sale_end(row)).min();
    end.is_none_or(|t| t > now).then_some(end)
}

fn index_layout(country: &str, data: &Value) -> HashMap<String, Offer> {
    let Some(currency) = epic_layout_currency(data, country) else {
        return HashMap::new();
    };
    let sections = modules(data);
    let rows = sections
        .iter()
        .flat_map(|m| items(&m["offers"]))
        .map(|r| &r["offer"]);
    let mut offers = HashMap::new();
    let now = library::now() as i64;
    for row in rows {
        let edition = row["offerType"] == "EDITION";
        if !(epic_base_game(row) || edition)
            || row["status"] != "ACTIVE"
            || row["isCodeRedemptionOnly"] == true
            || !crate::library::network::epic_region_allowed(row, country)
        {
            continue;
        }
        let raw = if edition {
            // catalogNs always points to the base game, also on deluxe offers.
            items(&row["offerMappings"])
                .find(|m| m["pageType"] == "offer")
                .map(|m| text(&m["pageSlug"]))
                .unwrap_or_default()
        } else {
            items(&row["offerMappings"])
                .chain(items(&row["catalogNs"]["mappings"]))
                .find(|m| m["pageType"] == "productHome")
                .map(|m| text(&m["pageSlug"]))
                .unwrap_or_else(|| text(&row["productSlug"]))
        };
        let Some(slug) = normalized_slug(raw) else {
            continue;
        };
        if edition != slug.contains("--")
            || offers.contains_key(slug)
            || text(&row["id"]).is_empty()
            || text(&row["namespace"]).is_empty()
        {
            continue;
        }
        let images = |kind: &'static str| {
            items(&row["keyImages"])
                .filter(move |image| image["type"] == kind)
                .map(|image| text(&image["url"]))
                .filter(|u| asset(u, false))
        };
        // Keep unavailable rows so a lookup by ID cannot revive the price.
        let deadline = offer_deadline(row, now);
        let offer = Offer {
            namespace: text(&row["namespace"]).into(),
            id: text(&row["id"]).into(),
            title: text(&row["title"]).into(),
            developer: text(&row["developerDisplayName"]).into(),
            publisher: text(&row["publisherDisplayName"]).into(),
            summary: text(&row["description"]).into(),
            release: first(&[text(&row["pcReleaseDate"]), text(&row["releaseDate"])]).into(),
            header: images("OfferImageWide").next().unwrap_or_default().into(),
            shots: images("featuredMedia")
                .take(32)
                .map(str::to_owned)
                .collect(),
            price: deadline.and_then(|_| cost(row, currency)),
            preorder: epic_preorder(row),
            sale_end: deadline.flatten(),
        };
        offers.insert(slug.to_owned(), offer);
    }
    offers
}

// Retain just the fields DASH displays. Reuse the store's refresh and regional
// disk cache instead of fetching and decoding the entire layout for each game.
#[cfg(not(test))]
pub(crate) fn remember_layout(country: &str, data: &Value) {
    CATALOG.remember(country, data);
}
impl CatalogCache {
    fn remember(&self, country: &str, data: &Value) {
        // A per-offer timeout permits a brief positive index. Only complete
        // layouts can establish an absent offer or replace a fresh full index.
        let offers = index_layout(country, data);
        if offers.is_empty() {
            return;
        }
        let addons = addons::regional(data, country);
        let mut cache = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let incomplete = data.get("errors").is_some();
        if incomplete
            && cache
                .as_ref()
                .is_some_and(|c| !c.incomplete && c.fresh_for(country))
        {
            return;
        }
        *cache = Some(Catalog {
            addons,
            country: country.into(),
            fetched: Instant::now(),
            incomplete,
            offers,
        });
    }

    // A warm storefront can legitimately omit a game. No second request can
    // add it until the regional feed refreshes.
    fn cached(&self, slug: &str, cc: &str) -> Option<Option<Offer>> {
        let cache = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let market = cache.as_ref().filter(|c| c.fresh_for(cc))?;
        let offer = market.offers.get(slug);
        (!market.incomplete || offer.is_some()).then(|| offer.cloned())
    }

    fn load(&self, slug: &str, cc: &str, fetch: impl FnOnce() -> Option<Value>) -> Option<Offer> {
        // Only a cold product load waits here. Browsing and the storefront's
        // own refresh can still read or replace the index during network I/O.
        let _request = self.loading.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(value) = self.cached(slug, cc) {
            return value;
        }
        let layout = fetch()?;
        if let Some(value) = self.cached(slug, cc) {
            return value;
        }
        self.remember(cc, &layout);
        self.cached(slug, cc)?
    }
}

fn trailer(video: &Value, header: &str, index: usize) -> Option<Media> {
    let raw = text(&video["recipes"]);
    if raw.len() > 256 * 1024 {
        return None;
    }
    let recipes: Value = serde_json::from_str(raw).ok()?;
    let mut thumbnail = text(&video["poster"]);
    let mut sources: Vec<_> = items(&recipes["output"])
        .map(text)
        .filter(|url| asset(url, true) && !url.contains("_webm."))
        .map(str::to_string)
        .collect();
    let locales = recipes.as_object()?;
    let preferred = ["ru", "ru-RU", "en-US", "en"];
    for rows in
        preferred
            .iter()
            .filter_map(|&loc| locales.get(loc))
            .chain(locales.iter().filter_map(|(loc, rows)| {
                (loc != "output" && !preferred.contains(&loc.as_str())).then_some(rows)
            }))
    {
        let before = sources.len();
        let mut poster = thumbnail;
        for recipe in items(rows) {
            if recipe["recipe"] == "video-webm" {
                continue;
            }
            for data in items(&recipe["outputs"]) {
                let url = text(&data["url"]);
                match text(&data["key"]) {
                    "manifest" if asset(url, true) => sources.push(url.into()),
                    "thumbnail" if !asset(poster, false) && asset(url, false) => poster = url,
                    _ => {}
                }
            }
        }
        // A locale may only have WebM, or a stale poster and no manifest.
        if sources.len() > before {
            thumbnail = poster;
            break;
        }
    }
    let mut seen = HashSet::new();
    sources.retain(|url| seen.insert(url.clone()));
    sources.sort_by_key(|s| {
        let path = s.split(['?', '#']).next().unwrap_or_default();
        if path.ends_with(".mp4") {
            0
        } else if path.ends_with(".m3u8") {
            1
        } else {
            2
        }
    });
    let url = sources.first()?.clone();
    let name = text(&video["title"]);
    Some(Media {
        video: true,
        url,
        sources,
        title: if name.chars().any(char::is_alphabetic) {
            name.to_owned()
        } else {
            format!("Трейлер {index}")
        },
        thumbnail: if asset(thumbnail, false) {
            thumbnail.to_owned()
        } else {
            header.into()
        },
    })
}
fn gallery(d: &Value, offer: &Offer, header: &str) -> Vec<Media> {
    let mut seen = HashSet::new();
    let mut media = vec![];
    let entries = items(&d["carousel"]["items"]).take(64);
    for v in entries
        .clone()
        .map(|e| &e["video"])
        .chain(std::iter::once(&d["hero"]["video"]))
    {
        if let Some(movie) = trailer(v, header, media.len() + 1) {
            if seen.insert(movie.url.clone()) {
                media.push(movie);
            }
        }
    }
    let mut n = 0;
    for url in entries
        .map(|e| text(&e["image"]["src"]))
        .chain(offer.shots.iter().map(String::as_str))
    {
        if asset(url, false) && seen.insert(url.to_owned()) {
            n += 1;
            media.push(Media {
                title: format!("Скриншот {n}"),
                url: url.into(),
                thumbnail: url.into(),
                ..Default::default()
            });
        }
    }
    media
}

fn readable(raw: &str) -> String {
    // Epic embeds markdown images and links inline with descriptions.
    let mut result = String::new();
    let mut tail = raw;
    while let Some((before, rest)) = tail.split_once('[') {
        let Some((label, end)) = rest
            .split_once("](")
            .and_then(|(label, end)| Some((label, end.split_once(')')?.1)))
        else {
            break;
        };
        if label.starts_with("![") {
            result.push_str(before);
            tail = end
                .strip_prefix("](")
                .and_then(|s| s.split_once(')'))
                .map_or(end, |(_, rest)| rest);
            continue;
        } else if let Some(prefix) = before.strip_suffix('!') {
            result.push_str(prefix)
        } else {
            result.push_str(before);
            result.push_str(label)
        }
        tail = end;
    }
    result.push_str(tail);
    result
        .replace("\\-", "-")
        .replace("**", "")
        .replace("##", "")
        .replace("&amp;", "&")
        .split_whitespace()
        .filter(|s| s.len() < 3 || !s.bytes().all(|b| b == b'='))
        .collect::<Vec<_>>()
        .join(" ")
}
fn description_sections(raw: &str) -> Vec<crate::article_data::Paragraph> {
    use crate::article_data::{paragraphs, Paragraph};
    if raw.len() > 512 * 1024 {
        return Vec::new();
    }
    let mut source = String::new();
    for line in raw.lines() {
        let line = line.trim();
        let kind = if line.starts_with('#') && line.trim_start_matches('#').starts_with(' ') {
            Some("h3")
        } else if line.starts_with("- ") || line.starts_with("* ") {
            Some("li")
        } else {
            None
        };
        let line = match kind {
            Some("h3") => line.trim_start_matches('#').trim_start(),
            Some("li") => &line[2..],
            _ => line,
        };
        let row = readable(line);
        if row.is_empty() {
            continue;
        }
        if let Some(tag) = kind {
            source.push_str(&format!("<{tag}>{row}</{tag}>\n"));
        } else {
            source.push_str(&row);
            source.push('\n');
        }
    }
    paragraphs(&source)
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !matches!(p,Paragraph::Text(t) if t.chars().all(|c|c=='-'||c=='=')))
        .collect()
}

fn genres(d: &Value) -> Vec<String> {
    items(&d["meta"]["tags"])
        .filter_map(|v| {
            Some(
                match text(v) {
                    "ACTION" => "Экшен",
                    "RPG" => "RPG",
                    "ADVENTURE" => "Приключения",
                    "SHOOTER" => "Шутер",
                    "SINGLE_PLAYER" => "Для одного игрока",
                    "MULTIPLAYER" => "Для нескольких игроков",
                    "CO_OP" => "Совместная игра",
                    "STRATEGY" => "Стратегия",
                    "OPEN_WORLD" => "Открытый мир",
                    "SIMULATION" => "Симулятор",
                    "RACING" => "Гонки",
                    "HORROR" => "Хоррор",
                    "INDIE" => "Инди",
                    "SURVIVAL" => "Выживание",
                    "SPORTS" => "Спорт",
                    _ => return None,
                }
                .to_owned(),
            )
        })
        .collect()
}
fn parse(slug: &str, root: &Value, offer: Option<Offer>, country: &str) -> Option<Details> {
    let (doc, editions) = facts::select(root, slug, country)?;
    let edition = editions
        .iter()
        .find(|e| e.current && doc["type"] == "offer");
    let version = edition.is_some();
    let edition_summary = edition.map_or("", |v| v.description.as_str());
    let d = &doc["data"];
    let catalog = &doc["offer"];
    let quoted = offer.is_some();
    let mut offer = offer
        .filter(|o| {
            let ns = first(&[
                text(&catalog["namespace"]),
                text(&doc["namespace"]),
                text(&root["namespace"]),
            ]);
            (ns.is_empty() || ns == o.namespace)
                && (text(&catalog["id"]).is_empty() || catalog["id"] == o.id)
        })
        .unwrap_or_default();
    if offer.sale_end.is_some_and(|t| t <= library::now() as i64) {
        offer.price = None;
    }
    let title = if let Some(selected) = edition {
        selected.title.as_str()
    } else {
        first(&[
            &offer.title,
            text(&d["navTitle"]),
            text(&doc["productName"]),
            text(&root["productName"]),
        ])
    };
    if title.is_empty() || (!version && !d.is_object() && offer.id.is_empty()) {
        return None;
    }
    let description = first(&[text(&d["about"]["description"]), edition_summary]);
    let hero = [
        offer.header.as_str(),
        text(&d["hero"]["backgroundImageUrl"]),
        text(&d["seo"]["image"]),
        text(&d["about"]["image"]["src"]),
    ]
    .into_iter()
    .find(|s| asset(s, false))
    .unwrap_or_default();
    let req = &d["requirements"];
    let sys =
        items(&req["systems"]).find(|s| text(&s["systemType"]).eq_ignore_ascii_case("windows"));
    let specs = |key: &str| {
        sys.into_iter()
            .flat_map(|s| items(&s["details"]))
            .filter_map(|row| {
                let v = text(&row[key]);
                if v.is_empty() {
                    return None;
                }
                Some(format!("{}: {}", text(&row["title"]), v))
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let attribution = |key: &str, meta: &str, fallback: &str| {
        let names = items(&d["meta"][meta])
            .map(text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        first(&[text(&d["about"][key]), fallback, &names]).to_owned()
    };
    let tags = genres(d);
    let media = gallery(d, &offer, hero);
    Some(Details {
        title: title.into(),
        header: hero.into(),
        summary: readable(first(&[
            text(&d["about"]["shortDescription"]),
            edition_summary,
            &offer.summary,
            text(&d["seo"]["description"]),
        ])),
        description: readable(description),
        paragraphs: description_sections(description).into(),
        developer: attribution("developerAttribution", "developer", &offer.developer),
        publisher: attribution("publisherAttribution", "publisher", &offer.publisher),
        release: date(first(&[
            offer.release.as_str(),
            text(&d["meta"]["releaseDate"]),
        ])),
        minimum: specs("minimum"),
        recommended: specs("recommended"),
        languages: items(&req["languages"])
            .map(text)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        tags: tags.clone(),
        genres: tags,
        media,
        // A reissue can retain the original CMS namespace (GTA V Enhanced).
        // Only accept that case when the exact new offer is in the regional feed.
        epic_facts: if (quoted && offer.id.is_empty())
            || (!quoted && root["namespace"] != catalog["namespace"])
        {
            None
        } else {
            facts::parse(root, doc, country, editions).map(|mut facts| {
                // A regional result can be explicitly unavailable. Preserve
                // that decision even if another country replaces the layout.
                if quoted && offer.price.is_none() {
                    facts.prices.reject_current(offer.preorder);
                }
                facts
            })
        },
        epic_quote_rejected: (quoted || version) && offer.price.is_none(),
        epic_expires: offer.sale_end,
        epic_price: offer.price.map(|p| p.label),
        ..Default::default()
    })
}

// A cold layout is much larger than the CMS document. Publish the exact
// game's gallery and requirements as soon as they're available. The final
// response alone may expose a regional price or update price history.
fn cold_documents(
    slug: &str,
    country: &str,
    preview: Option<oneshot::Sender<Details>>,
    content: impl FnOnce() -> Value,
    market: impl FnOnce() -> Option<Offer> + Send,
) -> (Value, Option<Offer>) {
    std::thread::scope(|s| {
        let job = s.spawn(market);
        let doc = content();
        if let Some(send) = preview.filter(|_| !job.is_finished()) {
            if let Some(mut page) = parse(slug, &doc, None, country) {
                page.epic_quote_rejected = true;
                let _ = send.send(page);
            }
        }
        (doc, job.join().unwrap_or_default())
    })
}

#[cfg(test)]
fn fetch(slug: &str, title: &str, region: Region) -> Option<Details> {
    fetch_page(slug, title, region, None)
}

pub(crate) fn fetch_page(
    slug: &str,
    title: &str,
    region: Region,
    preview: Option<oneshot::Sender<Details>>,
) -> Option<Details> {
    if !region.includes(Store::Epic) {
        return None;
    }
    let slug = slug_for(slug, title)?;
    let product = product_slug(&slug)?;
    let country = region.epic().to_ascii_uppercase();
    let content = || {
        ["ru", "en-US"]
            .iter()
            .find_map(|lang| {
                storefront_get(CMS, &format!("/api/{lang}/content/products/{product}"))
                    .filter(|v| product_document(v, product))
            })
            .unwrap_or_default()
    };
    let (doc, offer) = if let Some(offer) = CATALOG.cached(&slug, &country) {
        (content(), offer)
    } else {
        cold_documents(&slug, &country, preview, content, || {
            CATALOG.load(&slug, &country, || {
                storefront_get(
                    LAYOUT,
                    &format!("/storefrontLayout?locale=ru&country={country}"),
                )
            })
        })
    };
    let observation = if cfg!(any(test, feature = "previews")) {
        None
    } else {
        offer.as_ref().and_then(|o| o.observation(&country))
    };
    let mut details = parse(&slug, &doc, offer, &country)?;
    if let Some(facts) = &mut details.epic_facts {
        facts.prices.apply_catalog(&CATALOG);
        facts.attach_addons(&CATALOG, product, &country);
    }
    if let Some((filename, quote)) =
        observation.filter(|(_, q)| details.current_epic_price() == Some(&q.label))
    {
        let path = library::data_path().join("epic-prices").join(filename);
        crate::product_data::history(&path, quote, &mut details);
    }
    Some(details)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn product_home() -> Value {
        json!({"_slug":"sample", "namespace":"series", "pages":[
            {"type":"productHome", "_slug":"home",
                "productRatings":{"ratings":[
                    {"countryCodes":"US, CA", "title":"MATURE 17+"},
                    {"countryCodes":"DE", "title":"USK ab 18"}
                ]},
                "offer":{"namespace":"series", "id":"base", "hasOffer":true},
                "data":{"navTitle":"Sample",
                    "meta":{"platform":["Windows","Mac"]},
                    "requirements":{"accountRequirements":"ROCKSTAR_SOCIAL_CLUB",
                        "systems":[{"systemType":"Windows"},{"systemType":"macOS"},{"systemType":"Windows - UEFN"}]},
                    "editions":{"editions":[
                        {"namespace":"series", "offerId":"premium","slug":"/p/sample--ultimate",
                            "title":"Sample Ultimate","description":"**Бонус** [игры](https://example.com)"},
                        {"namespace":"series","offerId":"base","slug":"product/sample/home","title":"Sample"}
                    ]}}
            },
            {"type":"offer", "_slug":"ultimate",
                "offer":{"namespace":"series","id":"premium","type":"edition","hasOffer":true}}
        ]})
    }

    #[test]
    fn a_cold_market_does_not_delay_or_price_the_exact_cms_page() {
        let (send, first) = oneshot::channel();
        let (resume, waiting) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let worker = s.spawn(move || {
                cold_documents(
                    "sample--ultimate",
                    "US",
                    Some(send),
                    product_home,
                    move || {
                        waiting
                            .recv_timeout(std::time::Duration::from_secs(5))
                            .unwrap();
                        None
                    },
                )
            });
            let page = first.blocking_recv().unwrap();
            assert_eq!(page.title, "Sample Ultimate");
            assert_eq!(page.summary, "Бонус игры");
            assert!(page.epic_quote_rejected && page.current_epic_price().is_none());
            assert!(!worker.is_finished());
            resume.send(()).unwrap();
            let (doc, quote) = worker.join().unwrap();
            assert!(quote.is_none() && doc["_slug"] == "sample");
        });
    }

    fn sample_layout() -> Value {
        json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
            {"id":"sale","modules":[{"offers":[{"offer":{
                "status":"ACTIVE","offerType":"BASE_GAME","id":"base","namespace":"series",
                "productSlug":"sample/home","price":{"totalPrice":{"currencyCode":"USD",
                    "discountPrice":100,"originalPrice":100,"fmtPrice":{"discountPrice":"1 $"}}}
            }}]}]}
        ]}}}})
    }

    #[test]
    fn incomplete_offers_cannot_override_the_storefront_currency_on_product_pages() {
        let mut layout = sample_layout();
        let rows = layout["data"]["Storefront"]["storefrontModulesPaginated"]["modules"][0]
            ["modules"][0]["offers"]
            .as_array_mut()
            .unwrap();
        let price = &mut rows[0]["offer"]["price"]["totalPrice"];
        price["currencyCode"] = json!("CAD");
        price["fmtPrice"]["discountPrice"] = json!("1 CA$");
        let incomplete = json!({"offer":{"price":{"totalPrice":{"currencyCode":"USD"}}}});
        rows.extend([incomplete.clone(), incomplete]);
        let offers = index_layout("CA", &layout);
        assert_eq!(offers["sample"].price.as_ref().unwrap().label, "1 CA$");
    }

    #[test]
    fn simultaneous_product_requests_share_a_regional_index_including_misses() {
        let cache = CatalogCache::default();
        let requests = std::sync::atomic::AtomicUsize::new(0);
        let fetch = || {
            requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Some(sample_layout())
        };
        std::thread::scope(|s| {
            let a = s.spawn(|| cache.load("sample", "US", fetch));
            let b = s.spawn(|| cache.load("missing", "US", fetch));
            assert_eq!(a.join().unwrap().unwrap().id, "base");
            assert!(b.join().unwrap().is_none());
        });
        assert_eq!(requests.into_inner(), 1);
        assert!(matches!(cache.cached("missing", "US"), Some(None)));
        assert!(cache.cached("sample", "CA").is_none());
    }

    #[test]
    fn isolated_nested_epic_timeouts_never_establish_a_missing_product() {
        let mut partial = sample_layout();
        partial["data"]["Storefront"]["storefrontModulesPaginated"]["modules"][0]["modules"][0]
            ["offers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"offer":null}));
        partial["errors"] = json!([{
            "message":"OfferRes/offer: timeout of 2000ms exceeded",
            "path":["Storefront","storefrontModulesPaginated","modules",0,"modules",0,"offers",1,"offer"]
        }]);
        let cache = CatalogCache::default();
        cache.remember("US", &partial);
        assert_eq!(cache.cached("sample", "US").unwrap().unwrap().id, "base");
        assert!(cache.cached("unknown", "US").is_none());
        assert!(cache.cached("sample", "UA").is_none());
        cache.current.lock().unwrap().as_mut().unwrap().fetched -=
            std::time::Duration::from_secs(61);
        assert!(cache.cached("sample", "US").is_none());
        cache.remember("US", &sample_layout());
        cache.remember("US", &partial);
        assert!(matches!(cache.cached("unknown", "US"), Some(None)));
    }

    #[test]
    fn a_partial_layout_neither_caches_misses_nor_replaces_a_good_market() {
        let empty = json!({"data":{"Storefront":{"storefrontModulesPaginated":{
            "modules":[{"id":"sale"}]
        }}}});
        let mut unpriced = sample_layout();
        unpriced["data"]["Storefront"]["storefrontModulesPaginated"]["modules"][0]["modules"][0]
            ["offers"][0]["offer"]["price"] = Value::Null;
        let mut errors = sample_layout();
        errors["errors"] = json!([{"message":"Prices unavailable"}]);
        for partial in [empty, unpriced, errors] {
            let cache = CatalogCache::default();
            assert!(cache
                .load("sample", "US", || Some(partial.clone()))
                .is_none());
            assert!(cache.cached("missing", "US").is_none());
            let offer = cache
                .load("sample", "US", || Some(sample_layout()))
                .unwrap();
            assert_eq!(offer.id, "base");
            cache.remember("CA", &partial);
            assert!(cache.cached("sample", "CA").is_none());
            assert_eq!(cache.cached("sample", "US").unwrap().unwrap().id, "base");
        }
    }

    #[test]
    fn minimal_cms_keeps_the_exact_offer_only_in_allowed_regions() {
        let mut page = product_home();
        page["pages"][0]["data"] = json!({"navTitle":"Sample"});
        page["pages"][0]["productRatings"] = Value::Null;
        page["pages"][0]["regionBlock"] = json!("CA");
        let us = parse("sample", &page, None, "US")
            .unwrap()
            .epic_facts
            .unwrap();
        assert_eq!(
            us.prices.wishlist_offer("sample", "US"),
            Some(("series", "base"))
        );
        assert!(us.prices.wishlist_offer("sample", "CA").is_none());
        assert!(parse("sample", &page, None, "CA")
            .unwrap()
            .epic_facts
            .is_none());
    }

    #[test]
    fn regional_offer_must_be_live_and_cannot_outlast_its_sale() {
        let mut row = json!({"status":"ACTIVE","offerType":"BASE_GAME","productSlug":"sample",
            "id":"base","namespace":"series","expiryDate":"2090-01-01T00:00:00Z",
            "price":{"totalPrice":{"currencyCode":"USD","discountPrice":100,"originalPrice":200,
                "fmtPrice":{"discountPrice":"1 $"}}}});
        let indexed = |row: &Value| {
            let data = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
                {"offers":[{"offer":row}]}
            ]}}}});
            index_layout("US", &data).remove("sample").unwrap()
        };
        let end = timestamp(&row["expiryDate"]).unwrap();
        assert_eq!(indexed(&row).sale_end, Some(end));
        assert!(indexed(&row).price.is_some());
        assert!(offer_deadline(&row, end).is_none());
        row["price"]["lineOffers"] = json!([{"appliedRules":[{"endDate":"2080-01-01T00:00:00Z"}]}]);
        assert_eq!(indexed(&row).sale_end, sale_end(&row));
        for (field, date) in [
            ("expiryDate", "2000-01-01T00:00:00Z"),
            ("effectiveDate", "2080-01-01T00:00:00Z"),
            ("expiryDate", "invalid"),
        ] {
            let mut invalid = row.clone();
            invalid[field] = json!(date);
            assert!(indexed(&invalid).price.is_none());
        }
    }

    #[test]
    fn missing_epic_labels_use_confirmed_minor_units_without_guessing_precision() {
        let mut row = json!({"price":{"totalPrice":{
            "currencyCode":"UAH","originalPrice":99900,"discountPrice":74925
        }}});
        let price = cost(&row, "UAH").unwrap();
        assert_eq!(price.label, "749,25 ₴");
        assert_eq!(price.original.as_deref(), Some("999 ₴"));
        assert_eq!(price.sale, 25);
        assert!(cost(&row, "USD").is_none());
        row["price"]["totalPrice"]["currencyCode"] = json!("JPY");
        assert!(cost(&row, "JPY").is_none());
        row["price"]["totalPrice"]["currencyInfo"] = json!({"decimals":0});
        assert_eq!(cost(&row, "JPY").unwrap().label, "74925 JPY");
        row["price"]["totalPrice"]["currencyInfo"]["decimals"] = json!(9);
        assert!(cost(&row, "JPY").is_none());
    }

    #[test]
    fn a_placeholder_zero_is_not_a_free_release() {
        let mut row = json!({
            "price":{"totalPrice":{"currencyCode":"USD","discountPrice":0,"originalPrice":0}},
            "pcReleaseDate":"2999-10-12T12:00:00Z"
        });
        assert!(cost(&row, "USD").is_none());
        row["pcReleaseDate"] = json!("2010-10-12T12:00:00Z");
        assert_eq!(cost(&row, "USD").unwrap().label, "Бесплатно");
        row["price"]["totalPrice"] = json!({
            "currencyCode":"USD","discountPrice":100,"originalPrice":100,
            "fmtPrice":{"discountPrice":"Free"}
        });
        assert!(cost(&row, "USD").is_none());
    }

    #[test]
    fn epic_age_uses_the_store_region_and_is_not_a_player_review() {
        let page = product_home();
        let parsed = parse("sample", &page, None, "CA").unwrap();
        assert!(parsed.reviews.is_none() && parsed.steamdb_rating.is_none());
        let facts = parsed.epic_facts.unwrap();
        assert_eq!(facts.platforms, ["Windows", "macOS"]);
        assert_eq!(facts.age.as_deref(), Some("MATURE 17+"));
        assert_eq!(facts.account.as_deref(), Some("Rockstar Games Social Club"));
        let for_region = |cc| {
            parse("sample", &page, None, cc)
                .unwrap()
                .epic_facts
                .unwrap()
                .age
        };
        assert_eq!(for_region("DE").as_deref(), Some("USK ab 18"));
        assert_eq!(for_region("UA"), None);
    }

    #[test]
    fn epic_editions_require_both_a_matching_offer_and_a_matching_product_link() {
        let mut page = product_home();
        let editions = |p: &Value| {
            parse("sample", p, None, "US")
                .unwrap()
                .epic_facts
                .unwrap()
                .editions
        };
        let list = editions(&page);
        assert_eq!(list.len(), 2);
        assert!(list[0].current && !list[1].current);
        assert_eq!(list[1].slug, "sample--ultimate");
        assert_eq!(list[1].description, "Бонус игры");
        for invalid in [
            "/p/sample",
            "product/sample/another",
            "/p/../ultimate",
            "https://example.com",
        ] {
            page["pages"][0]["data"]["editions"]["editions"][0]["slug"] = json!(invalid);
            assert!(editions(&page).is_empty());
        }
        page["pages"][0]["data"]["editions"]["editions"][0]["slug"] =
            json!("product/sample/ultimate");
        assert_eq!(editions(&page)[1].slug, "sample--ultimate");
        page["pages"][1]["regionBlock"] = json!("US");
        assert!(editions(&page).is_empty());
        page["pages"][1]["regionBlock"] = json!("");
        page["pages"][1]["offer"]["namespace"] = json!("unrelated");
        assert!(editions(&page).is_empty());
    }

    #[test]
    fn edition_details_and_price_are_for_the_selected_offer_only() {
        let mut page = product_home();
        page["pages"][1]["data"] = json!({
            "navTitle":"Ultimate",
            "about":{"shortDescription":"Игра и дополнения", "description":"Включает сезонный пропуск."},
            "requirements":{"systems":[{"systemType":"Windows","details":[{"title":"ОС","minimum":"Windows 11"}]}]}
        });
        let row = |id: &str, kind: &str, amount: u64| {
            json!({"offer":{
                "status":"ACTIVE", "offerType":kind, "id":id, "namespace":"series",
                "catalogNs":{"mappings":[{"pageType":"productHome","pageSlug":"sample"}]},
                "offerMappings":[{"pageType":"offer","pageSlug":"sample--ultimate"}],
                "price":{"totalPrice":{"currencyCode":"USD","discountPrice":amount,"originalPrice":amount,
                    "fmtPrice":{"discountPrice":format!("{amount} USD")}}}
            }})
        };
        let data = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[{"offers":[
            row("premium", "EDITION", 24), row("base", "BASE_GAME", 14)
        ]}]}}}});
        let mut catalog = index_layout("US", &data);
        let slug = slug_for("/p/sample--ultimate", "").unwrap();
        assert_eq!(product_slug(&slug), Some("sample"));
        let base = catalog.remove("sample").unwrap();
        let edition = catalog.remove(&slug).unwrap();
        let details = parse(&slug, &page, Some(edition), "US").unwrap();
        assert_eq!(details.title, "Sample Ultimate");
        assert_eq!(details.summary, "Игра и дополнения");
        assert_eq!(details.description, "Включает сезонный пропуск.");
        assert_eq!(details.minimum, "ОС: Windows 11");
        assert_eq!(details.current_epic_price(), Some("24 USD"));
        let choices = details.epic_facts.unwrap().editions;
        assert!(choices[0].current && choices[0].slug == slug);
        assert!(!choices[1].current && choices[1].slug == "sample");
        let home = parse(&choices[1].slug, &page, Some(base.clone()), "US").unwrap();
        assert_eq!(home.current_epic_price(), Some("14 USD"));
        for other in [Some(base), None] {
            let unpriced = parse(&slug, &page, other, "US").unwrap();
            assert!(unpriced.epic_quote_rejected && unpriced.current_epic_price().is_none());
            assert_eq!(unpriced.title, "Sample Ultimate");
        }
    }

    #[test]
    fn requested_edition_never_falls_back_to_the_base_game() {
        let mut page = product_home();
        let key = "sample--ultimate";
        assert!(parse("sample--unknown", &page, None, "US").is_none());
        assert!(parse(key, &Value::Null, None, "US").is_none());
        let minimal = parse(key, &page, None, "US").unwrap();
        assert_eq!(minimal.title, "Sample Ultimate");
        assert_eq!(minimal.summary, "Бонус игры");
        page["pages"][1]["pageRegionBlock"] = json!("US");
        assert!(parse(key, &page, None, "US").is_none());
        assert!(parse(key, &page, None, "CA").is_some());
        page["pages"][1]["offer"]["id"] = json!("changed");
        assert!(parse(key, &page, None, "CA").is_none());
    }

    #[test]
    fn reissued_games_require_the_exact_regional_offer() {
        let mut page = product_home();
        page["namespace"] = json!("original");
        let product = |id: &str| Offer {
            namespace: "series".into(),
            id: id.into(),
            ..Default::default()
        };
        assert!(parse("sample", &page, None, "US")
            .unwrap()
            .epic_facts
            .is_none());
        assert!(parse("sample", &page, Some(product("wrong")), "US")
            .unwrap()
            .epic_facts
            .is_none());
        assert!(parse("sample", &page, Some(product("base")), "US")
            .unwrap()
            .epic_facts
            .is_some());
    }

    #[test]
    fn markdown_descriptions_preserve_sections_without_link_destinations() {
        use crate::article_data::Paragraph::*;
        let sections = description_sections(
            "## Город\nИстория [героя](https://example.com)\n- Режим\n* Уровни\n![photo](https://example.com/p.png)",
        );
        assert!(
            matches!(sections.as_slice(), [Heading(a),Text(b),Bullet(_),Bullet(_)] if a=="Город"&& b=="История героя")
        );
    }
    #[test]
    fn edition_and_currency_must_match() {
        let row = json!({"id":"game","namespace":"series","title":"Sample","status":"ACTIVE","offerType":"BASE_GAME",
            "price":{"totalPrice":{"currencyCode":"USD","discountPrice":1499,"originalPrice":2999,"fmtPrice":{"discountPrice":"14,99 $"}}},
            "catalogNs":{"mappings":[{"pageType":"productHome","pageSlug":"sample"}]},
            "countriesBlacklist":["FR"]});
        let data = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[{"offers":[{"offer":row}]}]}}}});
        assert!(index_layout("FR", &data).is_empty());
        assert!(cost(&row, "EUR").is_none());
        let mut offer = index_layout("US", &data).remove("sample").unwrap();
        let mut page = json!({"_slug":"sample","pages":[
            {"_slug":"dlc","data":{"navTitle":"Unrelated"}},
            {"_slug":"home","offer":{"id":"game","namespace":"series"},"data":{"navTitle":"Sample","requirements":{"systems":[
                {"systemType":"macOS","details":[{"title":"OS","minimum":"Mac"}]},
                {"systemType":"Windows","details":[{"title":"ОС","minimum":"Windows 10","recommended":"Windows 11"}]}
            ]}}}
        ]});
        let details = parse("sample", &page, Some(offer.clone()), "US").unwrap();
        assert_eq!(details.title, "Sample");
        assert_eq!(details.current_epic_price(), Some("14,99 $"));
        let (key, price) = offer.observation("US").unwrap();
        assert_eq!((price.price, price.sale), (1499, 50));
        assert!(key.ends_with("-US-USD.json"));
        assert_ne!(key, offer.observation("CA").unwrap().0);
        assert!(offer.observation("..").is_none());
        let mut other = offer.clone();
        other.id = "unrelated".into();
        assert_ne!(key, other.observation("US").unwrap().0);
        other.id = offer.id.clone();
        other.namespace = "../series".into();
        let other_name = other.observation("US").unwrap().0;
        assert_ne!(key, other_name);
        assert!(!other_name.contains('/'));
        other.price.as_mut().unwrap().currency = "EUR".into();
        assert_ne!(other_name, other.observation("US").unwrap().0);
        assert_eq!(details.minimum, "ОС: Windows 10");
        assert_eq!(details.recommended, "ОС: Windows 11");
        assert!(details.media.is_empty() && details.header.is_empty());
        page["pages"][1]["offer"]["id"] = json!("edition");
        let different = parse("sample", &page, Some(offer.clone()), "US").unwrap();
        assert!(different.epic_quote_rejected && different.current_epic_price().is_none());
        page["pages"][1]["offer"]["id"] = json!("game");
        offer.sale_end = Some(1);
        assert!(offer.observation("US").is_none());
        assert!(parse("sample", &page, Some(offer), "US")
            .unwrap()
            .epic_price
            .is_none());
        assert!(parse("unrelated", &page, None, "US").is_none());
    }
    #[test]
    fn both_trailer_formats_and_unique_images() {
        let shot = "https://cdn2.unrealengine.com/shot.jpg";
        let qs = json!({"output":[
            "https://epic-games-store-cdn.qstv.on.epicgames.com/output/demo/main_playlist_webm.mpd",
            "https://epic-games-store-cdn.qstv.on.epicgames.com/output/demo/output.mp4",
            "https://third-party.invalid/output.mp4"]});
        let recipes = json!({"en-US":[{"recipe":"video-fmp4","outputs":[
            {"key":"manifest","url":"https://media-cdn.epicgames.com/demo/demo.mpd"},
            {"key":"thumbnail","url":"https://media-cdn.epicgames.com/demo/preview.png"}
        ]}]});
        let content = json!({"carousel":{"items":[
            {"image":{"src":shot}},{"image":{"src":shot}},{"image":{"src":"http://cdn1.epicgames.com/image.jpg"}},
            {"video":{"recipes":qs.to_string()}},{"video":{"recipes":recipes.to_string()}},{"video":{"recipes":"{"}}
        ]}});
        let list = gallery(&content, &Offer::default(), shot);
        assert_eq!(list.len(), 3);
        assert!(list[0].video && list[0].url.ends_with("output.mp4"));
        assert_eq!(list[0].sources.len(), 1);
        assert!(list[1].video && list[1].url.ends_with(".mpd"));
        assert!(list[1].thumbnail.ends_with("preview.png"));
        assert_eq!(list[2].url, shot);
    }

    #[test]
    fn trailer_falls_back_to_the_first_playable_locale_and_preserves_query_strings() {
        let mp4 = "https://media-cdn.epicgames.com/demo/one.mp4?version=1";
        let other = "https://media-cdn.epicgames.com/demo/two.mp4";
        let hls = "https://media-cdn.epicgames.com/demo/master.m3u8";
        let recipes = json!({
            "ru":[{"recipe":"video-webm","outputs":[{"key":"manifest","url":hls}]}],
            "ru-RU":[{"outputs":[{"key":"thumbnail","url":"https://media-cdn.epicgames.com/wrong.png"}]}],
            "en-US":[{"recipe":"video-fmp4","outputs":[
                {"key":"manifest","url":hls},{"key":"manifest","url":mp4},
                {"key":"manifest","url":other},{"key":"manifest","url":mp4}
            ]}]
        });
        let movie = trailer(&json!({"recipes":recipes.to_string()}), "fallback", 1).unwrap();
        assert_eq!(movie.sources, [mp4, other, hls]);
        assert_eq!(movie.url, mp4);
        assert_eq!(movie.thumbnail, "fallback");
    }
    #[test]
    fn invalid_paths_and_markup() {
        for value in [
            "../path",
            "https://example.net",
            "x?value=1",
            "game/team",
            "game/home/home",
            "a%2fb",
        ] {
            assert!(slug_for(value, "example").is_none());
        }
        assert_eq!(slug_for("sample/home", "").as_deref(), Some("sample"));
        assert_eq!(normalized_slug(" /p/sample/home/ "), Some("sample"));
        assert_eq!(normalized_slug("p/sample--deluxe/"), Some("sample--deluxe"));
        assert_eq!(page_key("/p/"), "/p/");
        for value in [
            "file:///game",
            "https://cdn1.epicgames.com@host/shot.jpg",
            "https://cdn1.epicgames.com.example/shot.jpg",
            "https://user@cdn1.epicgames.com/image.jpg",
        ] {
            assert!(!asset(value, false))
        }
        assert_eq!(
            readable("![pic](https://img) **Text** [title](https://site)"),
            "Text title"
        );
        assert_eq!(
            readable("[![banner](https://img)](/offer) Игра\n=======\nТекст"),
            "Игра Текст"
        );
    }
    #[test]
    #[ignore = "read-only check of live public Epic CMS or captured anonymous documents"]
    fn epic_public_product_examples() {
        let fixtures = std::env::var_os("DASH_EPIC_FIXTURES").map(std::path::PathBuf::from);
        let read = |name: &str| -> Option<Value> {
            let dir = fixtures.as_ref()?;
            serde_json::from_slice(&std::fs::read(dir.join(format!("{name}.json"))).ok()?).ok()
        };
        let mut offers = read("storefront")
            .map(|v| index_layout("US", &v))
            .unwrap_or_default();
        for (slug, name) in [
            ("cyberpunk-2077", "cyber-content"),
            ("alan-wake-2", "wake-content"),
            ("grand-theft-auto-v", "gta-content"),
            ("fortnite", "fortnite-content"),
        ] {
            let d = if fixtures.is_some() {
                let offer = offers.remove(slug).expect("market offer");
                let doc = read(name).expect("CMS data");
                let details = parse(slug, &doc, Some(offer), "US").unwrap();
                assert!(details.epic_price.is_some(), "{slug} wrong edition");
                if matches!(slug, "cyberpunk-2077" | "alan-wake-2") {
                    let choice = &details.epic_facts.as_ref().unwrap().editions[1];
                    let version =
                        parse(&choice.slug, &doc, offers.remove(&choice.slug), "US").unwrap();
                    assert_eq!(version.title, choice.title);
                    assert!(!version.summary.is_empty() && version.summary != details.summary);
                    assert!(
                        !version.description.is_empty()
                            && version.description != details.description
                    );
                    assert!(version.epic_quote_rejected && version.current_epic_price().is_none());
                    assert_eq!(version.epic_facts.unwrap().editions[0].slug, choice.slug);
                }
                details
            } else {
                fetch(slug, "", Region::default()).expect("Epic page")
            };
            let videos = d.media.iter().filter(|m| m.video).count();
            if fixtures.is_some() {
                let info = d
                    .epic_facts
                    .as_ref()
                    .expect("public Epic product information");
                assert_eq!(info.account.as_deref(), Some("Epic Games"));
                assert!(info.platforms.iter().any(|name| name == "Windows"));
                if matches!(slug, "cyberpunk-2077" | "alan-wake-2") {
                    assert_eq!(info.editions.len(), 2);
                    assert!(info.editions[0].current && info.editions[0].slug == slug);
                }
                if matches!(slug, "cyberpunk-2077" | "grand-theft-auto-v") {
                    assert_eq!(info.age.as_deref(), Some("MATURE 17+"));
                }
            }
            eprintln!(
                "{slug}: {} videos, {} images, priced = {}",
                videos,
                d.media.len() - videos,
                d.epic_price.is_some()
            );
            assert!(!d.summary.is_empty() && !d.developer.is_empty() && !d.minimum.is_empty());
            assert!(videos > 0 && videos < d.media.len());
        }
    }

    #[test]
    #[ignore = "read-only check of standalone edition URLs in the public Epic store"]
    fn epic_live_edition_urls() {
        for slug in [
            "alan-wake-2--deluxe-edition",
            "cyberpunk-2077--ultimate-edition",
        ] {
            let version =
                fetch(&format!("/p/{slug}"), "", Region::default()).expect("selected Epic edition");
            let choices = version.epic_facts.as_ref().expect("edition metadata");
            assert_eq!(choices.editions[0].slug, slug);
            assert!(choices.editions[0].current);
            assert_eq!(version.title, choices.editions[0].title);
            assert!(!version.description.is_empty() && !version.summary.is_empty());
        }
    }

    #[test]
    #[ignore = "read-only check of live Epic CMS game requirements and editions"]
    fn epic_live_product_facts() {
        for (slug, account, minimum_editions) in [
            (
                "red-dead-redemption-2",
                Some("Rockstar Games Social Club"),
                2,
            ),
            ("control", None, 2),
            ("fall-guys", Some("Epic Games"), 0),
        ] {
            let doc = storefront_get(CMS, &format!("/api/ru/content/products/{slug}"))
                .expect("public Epic CMS");
            let facts = parse(slug, &doc, None, "US")
                .and_then(|d| d.epic_facts)
                .expect("game facts");
            assert!(facts.platforms.iter().any(|name| name == "Windows"));
            if let Some(expected) = account {
                assert_eq!(facts.account.as_deref(), Some(expected));
            }
            assert!(facts.editions.len() >= minimum_editions, "{slug}");
        }
    }
}
