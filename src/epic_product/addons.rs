//! Epic has both publisher-authored DLC pages and regional store offers.
//! Keep them out of the launchable game index and base game price history.
use super::{
    asset, cost, epic_preorder,
    facts::{allowed, label, valid_page},
    items, modules, offer_deadline,
    prices::valid_key,
    product_slug, text, CatalogCache, Facts, RegionalPrice,
};
use serde_json::Value;

pub(super) mod catalog;

#[cfg(test)]
mod tests;

const LIMIT: usize = 32;

#[derive(Clone, Debug)]
pub(crate) struct Addon {
    pub namespace: String,
    pub id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub image: Option<String>,
    pub season: bool,
    pub items: Vec<String>,
    pub expires: Option<i64>,
}

impl Addon {
    pub(crate) fn valid_at(&self, now: i64) -> bool {
        self.expires.is_none_or(|t| t > now)
    }

    pub(super) fn limit_expiry(&mut self, end: Option<i64>) {
        self.expires = self.expires.into_iter().chain(end).min();
    }
}

pub(super) struct Regional {
    item: Addon,
    price: Option<RegionalPrice>,
}

fn consumable(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    value.contains("currenc") || value.contains("consumable")
}

fn slug_matches(product: &str, slug: &str) -> bool {
    product_slug(slug) == Some(product)
        && slug.split_once("--").is_some_and(|(_, part)| {
            !part.starts_with('-') && !part.contains("--") && !part.ends_with('-')
        })
}

fn declared_item(root: &Value, entry: &Value, country: &str, ns: &str) -> Option<Addon> {
    let product = text(&root["_slug"]);
    let id = text(&entry["offerId"]);
    if !valid_key(id)
        || entry["namespace"] != ns
        || !allowed(entry, country)
        || !matches!(text(&entry["tag"]), "" | "dlc" | "expansion")
        || !matches!(
            text(&entry["type"]),
            "" | "addon" | "addOn" | "season" | "expansion"
        )
    {
        return None;
    }
    let mut matched = items(&root["pages"]).filter(|p| p["offer"]["id"] == id);
    let page = matched.next()?;
    if matched.next().is_some()
        || page["type"] != "addon"
        || !valid_page(root, page, country)
        || page["offer"]["namespace"] != ns
        || (!text(&page["namespace"]).is_empty() && page["namespace"] != ns)
        || !matches!(
            text(&page["offer"]["type"]),
            "" | "addon" | "addOn" | "expansion" | "season"
        )
        || epic_preorder(&page["offer"])
    {
        return None;
    }
    let suffix = text(&page["_slug"]);
    let slug = format!("{product}--{suffix}");
    let link = text(&entry["slug"]);
    let link = link.strip_prefix('/').unwrap_or(link);
    if !slug_matches(product, &slug)
        || !(link == format!("product/{product}/{suffix}") || link == format!("p/{slug}"))
    {
        return None;
    }
    let item = &page["item"];
    let catalog_id = text(&item["catalogId"]);
    let item_ids = (item["hasItem"] == true && item["namespace"] == ns && valid_key(catalog_id))
        .then(|| vec![catalog_id.to_owned()])
        .unwrap_or_default();
    let image = text(&entry["image"]["src"]);
    Some(Addon {
        namespace: ns.into(),
        id: id.into(),
        slug,
        title: label(&entry["title"], 192)?,
        description: label(&entry["description"], 1800).unwrap_or_default(),
        image: asset(image, false).then(|| image.to_owned()),
        season: entry["type"] == "season",
        items: item_ids,
        expires: offer_deadline(&page["offer"], crate::library::now() as i64)?,
    })
}

pub(super) fn declared(root: &Value, page: &Value, country: &str) -> Vec<Addon> {
    let ns = text(&page["offer"]["namespace"]);
    if page["type"] != "productHome" || !valid_key(ns) || root["namespace"] != ns {
        return vec![];
    }
    let rows = items(&page["data"]["dlc"]["dlc"])
        .take(128)
        .filter_map(|entry| declared_item(root, entry, country, ns))
        .filter(|item| page["offer"]["id"] != item.id)
        .collect::<Vec<_>>();
    rows.iter()
        .filter(|a| {
            rows.iter()
                .filter(|b| b.id == a.id || b.slug == a.slug)
                .count()
                == 1
        })
        .take(LIMIT)
        .cloned()
        .collect()
}

fn mapping<'a>(rows: &'a Value, kind: &str) -> Option<&'a str> {
    let mut values = items(rows)
        .filter(|m| m["pageType"] == kind)
        .map(|m| text(&m["pageSlug"]));
    let first = values.next()?;
    values.all(|other| other == first).then_some(first)
}

fn regional_item(row: &Value, country: &str) -> Option<Regional> {
    if row["offerType"] != "ADD_ON"
        || row["status"] != "ACTIVE"
        || row["isCodeRedemptionOnly"] == true
        || epic_preorder(row)
        || !crate::library::network::epic_region_allowed(row, country)
        || !items(&row["categories"]).any(|c| c["path"] == "addons/durable")
        || items(&row["categories"]).any(|c| consumable(text(&c["path"])))
    {
        return None;
    }
    let expires = offer_deadline(row, crate::library::now() as i64)?;
    let ns = text(&row["namespace"]);
    let id = text(&row["id"]);
    let product = mapping(&row["catalogNs"]["mappings"], "productHome")?;
    let slug = mapping(&row["offerMappings"], "offer")?;
    if !valid_key(ns) || !valid_key(id) || !slug_matches(product, slug) {
        return None;
    }
    let keys = row["items"].as_array()?;
    if keys.is_empty()
        || keys.len() > 64
        || !keys
            .iter()
            .all(|i| i["namespace"] == ns && valid_key(text(&i["id"])))
    {
        return None;
    }
    let image = items(&row["keyImages"])
        .filter(|k| k["type"] == "OfferImageWide")
        .map(|k| text(&k["url"]))
        .find(|url| asset(url, false))
        .map(str::to_owned);
    let price = cost(row, text(&row["price"]["totalPrice"]["currencyCode"]));
    Some(Regional {
        item: Addon {
            title: label(&row["title"], 192)?,
            description: label(&row["description"], 1800).unwrap_or_default(),
            namespace: ns.into(),
            id: id.into(),
            slug: slug.into(),
            image,
            season: false,
            items: keys.iter().map(|k| text(&k["id"]).to_owned()).collect(),
            expires,
        },
        price,
    })
}

pub(super) fn regional(data: &Value, country: &str) -> Vec<Regional> {
    modules(data)
        .iter()
        .flat_map(|m| items(&m["offers"]))
        .filter_map(|s| regional_item(&s["offer"], country))
        .take(256)
        .collect()
}

impl Facts {
    pub(super) fn attach_addons(&mut self, cache: &CatalogCache, product: &str, country: &str) {
        if !self.prices.base(product, country) {
            self.addons.clear();
            return;
        }
        let lock = cache.current.lock().unwrap_or_else(|e| e.into_inner());
        let listings = lock
            .as_ref()
            .filter(|m| m.fresh_for(country))
            .map_or(&[][..], |m| m.addons.as_slice());
        let now = crate::library::now() as i64;
        for row in listings {
            let a = &row.item;
            if self.addons.len() >= LIMIT {
                break;
            }
            if a.valid_at(now)
                && slug_matches(product, &a.slug)
                && !self.addons.iter().any(|p| p.id == a.id || p.slug == a.slug)
            {
                self.addons.push(a.clone());
            }
        }
        self.addons.retain_mut(|a| {
            let mut matched = false;
            let mut quote = None;
            let mut expires = None;
            if self
                .editions
                .iter()
                .any(|e| e.id == a.id || e.slug == a.slug)
            {
                return false;
            }
            for offer in listings
                .iter()
                .filter(|o| o.item.slug == a.slug || o.item.id == a.id)
            {
                if matched {
                    return false;
                }
                matched = true;
                let b = &offer.item;
                if b.slug != a.slug || b.id != a.id || b.namespace != a.namespace {
                    return false;
                }
                if !a.items.is_empty() && a.items != b.items {
                    return false;
                }
                a.items.clone_from(&b.items);
                if a.image.is_none() {
                    a.image.clone_from(&b.image);
                }
                quote = offer.price.as_ref();
                expires = b.expires;
            }
            a.limit_expiry(expires);
            a.valid_at(now) && self.prices.track_addon(a, quote, a.expires)
        });
    }
}
