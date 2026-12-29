//! Public product CMS data only. Regional age labels are not player scores.
use super::{items, readable, text, Edition, Facts};
use serde_json::Value;

fn countries(value: &Value, country: &str) -> bool {
    let matches = |s: &str| {
        s.split([',', ';', ' '])
            .any(|v| v.trim().eq_ignore_ascii_case(country))
    };
    match value {
        Value::Null => false,
        Value::String(s) => matches(s),
        Value::Array(values) => values.iter().any(|v| v.as_str().is_none_or(matches)),
        _ => true,
    }
}

pub(super) fn allowed(entry: &Value, country: &str) -> bool {
    !countries(&entry["regionBlock"], country)
        && !countries(&entry["pageRegionBlock"], country)
        && entry.get("regionRestrictions").is_none_or(|filter| {
            filter.is_null()
                || filter
                    .as_object()
                    .is_some_and(|v| v.keys().all(|k| k == "_type"))
        })
}

pub(super) fn label(value: &Value, max: usize) -> Option<String> {
    let source = text(value);
    if source.is_empty() || source.len() > max * 4 || source.contains(['<', '>']) {
        return None;
    }
    let s = readable(source);
    (!s.is_empty()
        && s.chars().count() <= max
        && !s.chars().any(char::is_control)
        && !s.contains("://"))
    .then_some(s)
}

fn age(root: &Value, page: &Value, country: &str) -> Option<String> {
    let local = &page["productRatings"]["ratings"];
    let labels = if local.is_array() || root["namespace"] != page["offer"]["namespace"] {
        local
    } else {
        &root["productRatings"]["ratings"]
    };
    let mut matched = items(labels)
        .filter(|r| countries(&r["countryCodes"], country))
        .filter_map(|r| label(&r["title"], 64));
    let age = matched.next()?;
    matched.all(|other| other == age).then_some(age)
}

fn platforms(data: &Value) -> Vec<String> {
    let mut result = Vec::new();
    for platform in items(&data["meta"]["platform"])
        .chain(items(&data["requirements"]["systems"]).map(|sys| &sys["systemType"]))
    {
        let name = match text(platform).to_ascii_lowercase().as_str() {
            "windows" => "Windows",
            "mac" | "macos" | "mac os" => "macOS",
            "android" => "Android",
            "ios" => "iOS",
            "linux" => "Linux",
            _ => continue,
        };
        if !result.iter().any(|s| s == name) {
            result.push(name.to_string());
        }
    }
    result
}

// The CMS has both /product/game/edition and /p/game--edition links. Resolve
// both against a page in the same document. Never follow an arbitrary CMS URL.
fn edition<'a>(
    root: &'a Value,
    home: &'a Value,
    entry: &Value,
    slug: &str,
    country: &str,
) -> Option<(&'a Value, Edition)> {
    let id = text(&entry["offerId"]);
    let namespace = &home["offer"]["namespace"];
    if id.is_empty()
        || entry["namespace"] != *namespace
        || !allowed(entry, country)
        || !matches!(text(&entry["tag"]), "" | "edition")
    {
        return None;
    }
    let base = home["offer"]["id"] == id;
    let (page, page_slug, old_path) = if base {
        (home, slug.to_owned(), format!("product/{slug}"))
    } else {
        let page = items(&root["pages"]).find(|p| {
            p["type"] == "offer"
                && p["offer"]["id"] == id
                && p["offer"]["namespace"] == *namespace
                && p["offer"]["hasOffer"] == true
                && matches!(text(&p["offer"]["type"]), "" | "edition")
                && allowed(p, country)
                && allowed(&p["offer"], country)
        })?;
        let suffix = text(&page["_slug"]);
        if suffix.is_empty()
            || !suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return None;
        }
        (
            page,
            format!("{slug}--{suffix}"),
            format!("product/{slug}/{suffix}"),
        )
    };
    let path = text(&entry["slug"]);
    let path = path.strip_prefix('/').unwrap_or(path);
    if page_slug.len() > 200
        || !(path == format!("p/{page_slug}")
            || path == old_path
            || base && path == format!("{old_path}/home"))
    {
        return None;
    }
    Some((
        page,
        Edition {
            id: id.into(),
            title: label(&entry["title"], 192)?,
            description: label(&entry["description"], 1800).unwrap_or_default(),
            slug: page_slug,
            current: false,
        },
    ))
}

pub(super) fn valid_page(root: &Value, page: &Value, country: &str) -> bool {
    let offer = &page["offer"];
    country.len() == 2
        && country.bytes().all(|b| b.is_ascii_alphabetic())
        && !text(&root["_slug"]).is_empty()
        && !text(&offer["id"]).is_empty()
        && offer["hasOffer"] == true
        && !text(&offer["namespace"]).is_empty()
        && allowed(root, country)
        && allowed(page, country)
        && allowed(offer, country)
}

// Both the selector and the details page must name the same offer. An invalid
// edition is not a request for the base game, even if it has a valid price.
pub(super) fn select<'a>(
    root: &'a Value,
    requested: &str,
    country: &str,
) -> Option<(&'a Value, Vec<Edition>)> {
    let slug = super::product_slug(requested)?;
    if !text(&root["_slug"]).is_empty() && root["_slug"] != slug {
        return None;
    }
    let home = items(&root["pages"])
        .find(|p| p["type"] == "productHome" || p["_slug"] == "home")
        .unwrap_or(root);
    let mut selected = (requested == slug).then_some(home);
    let mut editions = Vec::<Edition>::new();
    if home["type"] == "productHome" && valid_page(root, home, country) {
        for row in items(&home["data"]["editions"]["editions"]).take(24) {
            let Some((page, mut item)) = edition(root, home, row, slug, country) else {
                continue;
            };
            item.current = item.slug == requested;
            if item.current {
                if selected.is_some_and(|prev| prev["offer"]["id"] != page["offer"]["id"]) {
                    return None;
                }
                selected = Some(page);
            }
            if !editions.iter().any(|e| e.slug == item.slug) {
                editions.push(item);
            }
        }
    }
    editions.sort_by_key(|e| !e.current);
    Some((selected?, editions))
}

pub(super) fn parse(
    root: &Value,
    page: &Value,
    country: &str,
    mut editions: Vec<Edition>,
) -> Option<Facts> {
    if !matches!(text(&page["type"]), "productHome" | "offer") || !valid_page(root, page, country) {
        return None;
    }
    let data = &page["data"];
    let platforms = platforms(data);
    let account = match text(&data["requirements"]["accountRequirements"]) {
        "EPIC_ACCOUNT" => Some("Epic Games".to_owned()),
        "ROCKSTAR_SOCIAL_CLUB" => Some("Rockstar Games Social Club".to_owned()),
        _ => None,
    };
    let age = age(root, page, country);
    if editions.len() < 2 || !editions.iter().any(|e| e.current) {
        editions.clear();
    }
    let addons = super::addons::declared(root, page, country);
    // A valid offer still needs an exact price lookup and wishlist identity
    // when the publisher omits every optional display field.
    Some(Facts {
        addons,
        platforms,
        account,
        age,
        prices: super::prices::Prices::new(page, country, &editions, text(&root["_slug"])),
        editions,
    })
}
