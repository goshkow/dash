//! Epic's Wishlist is scoped to the signed-in account. Catalog item ids
//! identify licenses, not these offers, and are never substituted here.
use crate::epic_product::{asset, product_slug, sale_end};
use crate::library::network::{epic_base_game, epic_preorder};
use egs_api::EpicGames;
use reqwest::{header::CONTENT_TYPE, redirect::Policy, Client, StatusCode};
use serde_json::{json, Value};
use std::{collections::HashSet, future::Future, time::Duration};

mod change;
pub(super) use change::change;

const ENDPOINT: &str = "https://launcher.store.epicgames.com/graphql";
const PAGE: usize = 50;
const MAX_ITEMS: usize = 1000;
// Some storefronts clamp a 50-row request to 20 or 25 rows. Budget for
// the smaller batch and one final empty response, still under the timeout.
const MAX_PAGES: usize = MAX_ITEMS.div_ceil(20) + 1;
const MAX_REPLY: usize = 1024 * 1024;
const IDS: &str = r#"
query DashWishlistIds($start: Int, $count: Int) {
  Wishlist {
    wishlistItems(start: $start, count: $count) {
      elements { namespace offerId }
    }
  }
}"#;
const QUERY: &str = r#"
query DashWishlist($country: String!, $locale: String, $start: Int, $count: Int) {
  Wishlist {
    wishlistItems(start: $start, count: $count) {
      elements {
        namespace offerId
        offer(locale: $locale) {
          id namespace title productSlug offerType status isCodeRedemptionOnly
          countriesBlacklist countriesWhitelist expiryDate effectiveDate
          prePurchase releaseDate pcReleaseDate
          categories { path }
          items { namespace id }
          keyImages { type url }
          catalogNs { mappings(pageType: "productHome") { pageSlug pageType } }
          offerMappings { pageSlug pageType }
          price(country: $country) {
            totalPrice {
              currencyCode originalPrice discountPrice
              fmtPrice(locale: $locale) { discountPrice }
            }
            lineOffers { appliedRules { endDate } }
          }
        }
      }
    }
  }
}"#;

#[derive(Clone)]
pub(super) struct Item {
    pub(super) namespace: String,
    pub(super) offer_id: String,
    pub(super) title: String,
    pub(super) slug: String,
    pub(super) cover: String,
    pub(super) price: Option<String>,
    pub(super) sale: u32,
    pub(super) items: Vec<String>,
    pub(super) expires: Option<i64>,
    pub(super) sale_end: Option<i64>,
}

/// Membership and display eligibility differ for expired, unavailable and
/// delisted offers. Only return a snapshot after reading the entire list.
#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) items: Vec<Item>,
    pub(super) ids: HashSet<(String, String)>,
}

#[cfg(any(test, feature = "previews"))]
impl From<Vec<Item>> for Snapshot {
    fn from(items: Vec<Item>) -> Self {
        let ids = items
            .iter()
            .map(|row| (row.namespace.clone(), row.offer_id.clone()))
            .collect();
        Self { items, ids }
    }
}

fn owner_matches(user: &str, account: &str) -> bool {
    user.len() == 32
        && user.bytes().all(|c| c.is_ascii_hexdigit())
        && account.eq_ignore_ascii_case(user)
}

fn valid_country(country: &str) -> bool {
    country.len() == 2 && country.bytes().all(|c| c.is_ascii_alphabetic())
}

fn country_code(country: &str) -> Result<String, ()> {
    valid_country(country)
        .then(|| country.to_ascii_uppercase())
        .ok_or(())
}

async fn post(client: &Client, api: &EpicGames, user: &str, body: Value) -> Result<Value, ()> {
    let request = {
        let session = api.user_details();
        if !owner_matches(user, session.account_id.as_deref().ok_or(())?)
            || session
                .expires_at
                .as_ref()
                .is_some_and(|t| t.timestamp() <= crate::library::now() as i64)
        {
            return Err(());
        }
        let token = session.access_token().filter(|s| !s.is_empty()).ok_or(())?;
        client
            .post(ENDPOINT)
            .header(CONTENT_TYPE, "application/json")
            .bearer_auth(token)
            .body(body.to_string())
    };
    let mut reply = request.send().await.map_err(|_| ())?;
    let kind = reply
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .ok_or(())?
        .trim();
    if reply.status() != StatusCode::OK
        || !(kind.eq_ignore_ascii_case("application/json")
            || kind.eq_ignore_ascii_case("application/graphql-response+json"))
        || reply.content_length().is_some_and(|n| n > MAX_REPLY as u64)
    {
        return Err(());
    }
    let mut bytes = Vec::new();
    while let Some(part) = reply.chunk().await.map_err(|_| ())? {
        if part.len() > MAX_REPLY - bytes.len() {
            return Err(());
        }
        bytes.extend_from_slice(&part);
    }
    serde_json::from_slice(&bytes).map_err(|_| ())
}

fn client() -> Result<Client, ()> {
    Client::builder()
        .user_agent(concat!("DASH/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .no_proxy()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| ())
}

pub(super) async fn list(api: &EpicGames, user: &str, country: &str) -> Result<Snapshot, ()> {
    let country = country_code(country)?;
    let client = client()?;
    let mut send = |body| post(&client, api, user, body);
    tokio::time::timeout(Duration::from_secs(30), read(&mut send, Some(&country)))
        .await
        .map_err(|_| ())?
}

// No total is returned. A server may clamp the page size, so advance by
// actual raw membership and require an empty page before authorizing a write.
async fn read<F: Future<Output = Result<Value, ()>>>(
    send: &mut impl FnMut(Value) -> F,
    country: Option<&str>,
) -> Result<Snapshot, ()> {
    let mut snapshot = Snapshot::default();
    for _ in 0..MAX_PAGES {
        let start = snapshot.ids.len();
        let request = match country {
            Some(country) => json!({
                "operationName":"DashWishlist", "query":QUERY,
                "variables":{"country":country, "locale":"ru", "start":start, "count":PAGE}
            }),
            None => json!({
                "operationName":"DashWishlistIds", "query":IDS,
                "variables":{"start":start, "count":PAGE}
            }),
        };
        let reply = send(request).await?;
        append(&reply, country, &mut snapshot.ids, &mut snapshot.items)?;
        if start == snapshot.ids.len() {
            return Ok(snapshot);
        }
    }
    Err(())
}

fn wishlist(body: &Value) -> Result<&Value, ()> {
    if body
        .get("errors")
        .is_some_and(|e| !e.as_array().is_some_and(Vec::is_empty))
    {
        return Err(());
    }
    body["data"].get("Wishlist").ok_or(())
}

fn append(
    body: &Value,
    country: Option<&str>,
    seen: &mut HashSet<(String, String)>,
    items: &mut Vec<Item>,
) -> Result<(), ()> {
    let rows = wishlist(body)?["wishlistItems"]["elements"]
        .as_array()
        .ok_or(())?;
    if rows.len() > PAGE || rows.len() > MAX_ITEMS.saturating_sub(seen.len()) {
        return Err(());
    }
    for row in rows {
        let namespace = id(&row["namespace"]).ok_or(())?;
        let offer_id = id(&row["offerId"]).ok_or(())?;
        // A repeated page or a concurrent reordering would produce a
        // partial list. Discard the whole in-flight response instead.
        if !seen.insert((namespace.to_owned(), offer_id.to_owned())) {
            return Err(());
        }
        if let Some(country) = country {
            if let Some(item) = item(row.get("offer").ok_or(())?, namespace, offer_id, country) {
                items.push(item);
            }
        }
    }
    Ok(())
}

fn id(v: &Value) -> Option<&str> {
    let s = v.as_str()?;
    valid_id(s).then_some(s)
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn rows(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn label(v: &Value, limit: usize) -> Option<&str> {
    let s = v.as_str()?.trim();
    (!s.is_empty() && s.len() <= limit && !s.chars().any(char::is_control)).then_some(s)
}

fn slug(offer: &Value) -> Option<&str> {
    let edition = offer["offerType"] == "EDITION";
    if !edition && !epic_base_game(offer) {
        return None;
    }
    let mut home = None;
    let mut variant = None;
    // The catalog maps all editions to the base page. Only the direct offer
    // mapping can identify a particular edition.
    let catalog = rows(&offer["catalogNs"]["mappings"]).filter(|m| m["pageType"] == "productHome");
    for mapping in rows(&offer["offerMappings"]).chain(catalog) {
        let kind = mapping["pageType"].as_str()?;
        if kind != "productHome" && !(edition && kind == "offer") {
            continue;
        }
        let path = mapping["pageSlug"].as_str()?;
        let path = path.strip_suffix("/home").unwrap_or(path);
        let base = product_slug(path)?;
        if home.replace(base).is_some_and(|old| old != base) {
            return None;
        }
        if kind == "offer" {
            if path == base || variant.replace(path).is_some_and(|old| old != path) {
                return None;
            }
        } else if path != base {
            return None;
        }
    }
    if let Some(path) = offer["productSlug"].as_str().filter(|v| !v.is_empty()) {
        let path = path.strip_suffix("/home").unwrap_or(path);
        let base = product_slug(path)?;
        if home.replace(base).is_some_and(|old| old != base)
            || (base != path && variant != Some(path))
        {
            return None;
        }
    }
    if edition {
        variant
    } else {
        home
    }
}

fn price(offer: &Value, country: &str, now: i64) -> Option<(String, u32)> {
    let total = &offer["price"]["totalPrice"];
    let currency = total["currencyCode"].as_str()?;
    let amount = total["discountPrice"].as_u64()?;
    let full = total["originalPrice"].as_u64()?;
    if currency.len() != 3
        || !currency.bytes().all(|c| c.is_ascii_uppercase())
        || (country == "US" && currency != "USD")
        || (country == "UA" && currency != "UAH")
        || amount > full
    {
        return None;
    }
    if amount < full
        && rows(&offer["price"]["lineOffers"])
            .flat_map(|line| rows(&line["appliedRules"]))
            .any(|rule| {
                !rule["endDate"].is_null()
                    && rule["endDate"]
                        .as_str()
                        .and_then(|v| v.parse::<jiff::Timestamp>().ok())
                        .is_none()
            })
    {
        return None;
    }
    let ends = sale_end(offer);
    if amount < full && ends.is_some_and(|t| t <= now) {
        return None;
    }
    if amount == 0 {
        if epic_preorder(offer) || (full > 0 && ends.is_none()) {
            return None;
        }
        return Some(("Бесплатно".into(), if full > 0 { 100 } else { 0 }));
    }
    let cost = label(&total["fmtPrice"]["discountPrice"], 80)?;
    let sale = if full > amount {
        (((full - amount) as f64 / full as f64) * 100.)
            .round()
            .clamp(1., 99.) as u32
    } else {
        0
    };
    Some((cost.to_owned(), sale))
}

fn item(offer: &Value, namespace: &str, offer_id: &str, country: &str) -> Option<Item> {
    let now = crate::library::now() as i64;
    if offer["namespace"] != namespace
        || offer["id"] != offer_id
        || offer["status"] != "ACTIVE"
        || offer["isCodeRedemptionOnly"] == true
        || !crate::library::network::epic_region_allowed(offer, country)
    {
        return None;
    }
    let mut expires = None;
    for (field, expiry) in [("expiryDate", true), ("effectiveDate", false)] {
        if !offer[field].is_null() {
            let stamp = offer[field]
                .as_str()?
                .parse::<jiff::Timestamp>()
                .ok()?
                .as_second();
            if expiry {
                expires = Some(stamp);
            }
            if (expiry && stamp <= now) || (!expiry && stamp > now) {
                return None;
            }
        }
    }
    let title = label(&offer["title"], 512)?;
    let slug = slug(offer)?;
    let cover = ["OfferImageWide", "Thumbnail", "OfferImageTall"]
        .into_iter()
        .find_map(|kind| {
            rows(&offer["keyImages"])
                .filter(|img| img["type"] == kind)
                .filter_map(|img| img["url"].as_str())
                .find(|url| !url.contains(['?', '#']) && asset(url, false))
        })
        .unwrap_or_default();
    let (price, sale) =
        price(offer, country, now).map_or((None, 0), |(cost, pct)| (Some(cost), pct));
    Some(Item {
        namespace: namespace.into(),
        offer_id: offer_id.into(),
        title: title.into(),
        slug: slug.into(),
        cover: cover.into(),
        items: crate::library::network::epic_items(offer),
        expires,
        sale_end: sale_end(offer),
        price,
        sale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "0123456789abcdef0123456789abcdef";
    const IMAGE: &str = "https://cdn1.epicgames.com/test/wide.jpg";

    fn offer() -> Value {
        json!({
            "id":"a1", "namespace":"series", "offerType":"BASE_GAME",
            "title":"Тест", "status":"ACTIVE", "isCodeRedemptionOnly":false,
            "catalogNs":{"mappings":[{"pageType":"productHome","pageSlug":"sample"}]},
            "productSlug":"sample/home",
            "keyImages":[{"type":"OfferImageWide","url":IMAGE}],
            "price":{"totalPrice":{"currencyCode":"USD","discountPrice":1500,
                "originalPrice":2000,"fmtPrice":{"discountPrice":"15,00 $"}}}
        })
    }

    fn reply(rows: Value) -> Value {
        json!({"data":{"Wishlist":{"wishlistItems":{"elements":rows}}}})
    }

    fn parse(offer: Value) -> Option<Item> {
        let data = reply(json!([{"namespace":"series","offerId":"a1","offer":offer}]));
        let mut items = Vec::new();
        append(&data, Some("US"), &mut HashSet::new(), &mut items).unwrap();
        items.pop()
    }

    #[test]
    fn owner_and_country_are_bound_before_the_query() {
        assert!(owner_matches(OWNER, &OWNER.to_ascii_uppercase()));
        assert!(!owner_matches(OWNER, "ffffffffffffffffffffffffffffffff"));
        assert!(!owner_matches("me", "me"));
        assert_eq!(country_code("us").unwrap(), "US");
        assert!(country_code("USD").is_err());
        assert!(country_code("").is_err());
        assert!(!QUERY.contains("mutation"));
    }

    #[test]
    fn rejects_other_offers_and_unavailable_games() {
        let row = parse(offer()).unwrap();
        assert_eq!(
            (row.namespace.as_str(), row.offer_id.as_str()),
            ("series", "a1")
        );
        assert_eq!(row.title, "Тест");
        assert_eq!(row.slug, "sample");
        assert_eq!(row.cover, IMAGE);
        assert_eq!(row.price.as_deref(), Some("15,00 $"));
        assert_eq!(row.sale, 25);
        assert!(parse(Value::Null).is_none());
        for (field, invalid) in [
            ("id", json!("a2")),
            ("namespace", json!("other")),
            ("status", json!("INACTIVE")),
            ("isCodeRedemptionOnly", json!(true)),
            ("offerType", json!("DLC")),
            ("countriesBlacklist", json!(["US"])),
            ("countriesWhitelist", json!(["FR"])),
            ("expiryDate", json!("2001-01-01T00:00:00Z")),
            ("effectiveDate", json!("2099-01-01T00:00:00Z")),
            ("productSlug", json!("other/home")),
            ("productSlug", json!("sample/../other")),
        ] {
            let mut o = offer();
            o[field] = invalid;
            assert!(parse(o).is_none(), "{field}");
        }
    }

    #[test]
    fn both_regional_lists_require_valid_country_codes_and_ignore_case() {
        for field in ["countriesWhitelist", "countriesBlacklist"] {
            for bad in [
                json!("US"),
                json!({"code":"US"}),
                json!(false),
                json!([null]),
                json!(["usa"]),
                json!(["u1"]),
                json!(["ñ"]),
                json!(["US", "bad"]),
                json!(["ca", 42]),
                json!(["ca", "us "]),
            ] {
                let mut o = offer();
                o[field] = bad;
                assert!(parse(o).is_none());
            }
        }
        let mut o = offer();
        o["countriesBlacklist"] = Value::Null;
        o["countriesWhitelist"] = json!([]);
        assert!(parse(o.clone()).is_some());
        o["countriesWhitelist"] = json!(["us", "Ca"]);
        o["countriesBlacklist"] = json!(["fr"]);
        assert!(parse(o.clone()).is_some());
        o["countriesBlacklist"] = json!(["uS"]);
        assert!(parse(o).is_none());
    }

    #[test]
    fn ukraine_never_shows_a_quote_from_another_region() {
        let mut o = offer();
        let ua = |o: &Value| item(o, "series", "a1", "UA").unwrap();
        let hidden = ua(&o);
        assert!(hidden.price.is_none() && hidden.sale == 0);
        o["price"]["totalPrice"]["currencyCode"] = json!("UAH");
        o["price"]["totalPrice"]["fmtPrice"]["discountPrice"] = json!("15 ₴");
        let accepted = ua(&o);
        assert_eq!(accepted.price.as_deref(), Some("15 ₴"));
        assert_eq!(accepted.sale, 25); // 20 ₴ → 15 ₴
        assert!(parse(o).unwrap().price.is_none());
    }

    #[test]
    fn clamped_pages_reach_the_item_limit_and_check_the_end() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for cap in [20, 25] {
            let mut offsets = Vec::new();
            let mut send = |body: Value| {
                let start = body["variables"]["start"].as_u64().unwrap() as usize;
                offsets.push(start);
                let rows = (start..(start + cap).min(MAX_ITEMS))
                    .map(|n| json!({"namespace":"test","offerId":n.to_string()}))
                    .collect();
                std::future::ready(Ok(reply(Value::Array(rows))))
            };
            let snapshot = rt.block_on(read(&mut send, None)).unwrap();
            assert_eq!(snapshot.ids.len(), MAX_ITEMS);
            assert_eq!(offsets, (0..=MAX_ITEMS).step_by(cap).collect::<Vec<_>>());
        }
    }

    #[test]
    fn editions_require_an_explicit_matching_offer_page() {
        let mut o = offer();
        o["offerType"] = json!("EDITION");
        assert!(parse(o.clone()).is_none());
        o["offerMappings"] = json!([{"pageType":"offer","pageSlug":"sample--gold"}]);
        assert_eq!(parse(o.clone()).unwrap().slug, "sample--gold");
        for invalid in ["sample", "other--gold", "sample--", "sample--gold#url"] {
            o["offerMappings"][0]["pageSlug"] = json!(invalid);
            assert!(parse(o.clone()).is_none());
        }
    }

    #[test]
    fn avoids_stale_prices_and_nonpublic_images() {
        let mut o = offer();
        o["price"]["totalPrice"]["currencyCode"] = json!("EUR");
        o["keyImages"][0]["url"] = json!("https://cdn1.epicgames.com.evil.invalid/cover.jpg");
        let row = parse(o).unwrap();
        assert!(row.price.is_none() && row.cover.is_empty() && row.sale == 0);
        let mut o = offer();
        o["price"]["lineOffers"] = json!([{"appliedRules":[{"endDate":"2001-01-01T00:00:00Z"}]}]);
        assert!(parse(o.clone()).unwrap().price.is_none());
        o["price"]["totalPrice"]["discountPrice"] = json!(0);
        o["price"]["lineOffers"] = json!([]);
        assert!(parse(o.clone()).unwrap().price.is_none());
        o["price"]["lineOffers"] = json!([{"appliedRules":[{"endDate":"2099-01-01T00:00:00Z"}]}]);
        let row = parse(o).unwrap();
        assert_eq!(row.price.as_deref(), Some("Бесплатно"));
        assert_eq!(row.sale, 100);
        assert!(row.sale_end.is_some());
        let mut malformed = offer();
        malformed["price"]["totalPrice"]["discountPrice"] = json!(1);
        malformed["price"]["lineOffers"] = json!([{"appliedRules":[{"endDate":"?"}]}]);
        assert!(parse(malformed).unwrap().price.is_none());
    }

    #[test]
    fn paginates_by_all_rows_and_rejects_repeated_or_partial_responses() {
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let rows = (0..PAGE)
            .map(|id| json!({"namespace":"s","offerId":id.to_string(),"offer":null}))
            .collect();
        let data = reply(Value::Array(rows));
        append(&data, Some("US"), &mut seen, &mut items).unwrap();
        assert!(items.is_empty());
        assert_eq!(seen.len(), PAGE);
        assert!(append(&data, Some("US"), &mut seen, &mut items).is_err());
        let mut end = reply(json!([]));
        append(&end, Some("US"), &mut seen, &mut items).unwrap();
        end["errors"] = json!([{"message":"Forbidden"}]);
        assert!(append(&end, Some("US"), &mut seen, &mut items).is_err());
        assert!(append(&reply(Value::Null), Some("US"), &mut seen, &mut items).is_err());
        let large = reply(Value::Array(vec![Value::Null; PAGE + 1]));
        assert!(append(&large, Some("US"), &mut seen, &mut items).is_err());
    }
}
