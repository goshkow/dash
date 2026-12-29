//! Catalog item IDs establish the relationship to the game. Only the regional
//! price service can confirm availability, since bulk item metadata uses US.
use super::{asset, consumable, label, product_slug, valid_key, Addon, LIMIT};
use egs_api::{
    api::types::{asset_info::AssetInfo, catalog_offer::CatalogOffer, price::PriceResponse},
    EpicGames,
};
use std::collections::{HashMap, HashSet};

const PAGE_SIZE: i64 = 64;
const MAX_PAGES: usize = 4;
const BULK_SIZE: usize = 32;
const MAX_ITEMS: usize = 64;

fn date(s: &str) -> Option<i64> {
    s.parse::<jiff::Timestamp>().ok().map(|t| t.as_second())
}

fn active(row: &CatalogOffer, ns: &str, now: i64) -> bool {
    let mut ids = HashSet::new();
    row.namespace.as_deref() == Some(ns)
        && valid_key(&row.id)
        && row.status.as_deref() == Some("ACTIVE")
        && row.is_code_redemption_only != Some(true)
        && row
            .effective_date
            .as_deref()
            .is_none_or(|s| date(s).is_some_and(|t| t <= now))
        && row
            .expiry_date
            .as_deref()
            .is_none_or(|s| date(s).is_some_and(|t| t > now))
        && !row.categories.iter().any(|c| consumable(&c.path))
        && (1..=MAX_ITEMS).contains(&row.items.len())
        && row
            .items
            .iter()
            .all(|i| i.namespace.as_deref() == Some(ns) && valid_key(&i.id) && ids.insert(&i.id))
}

fn select<'a>(
    rows: &'a [CatalogOffer],
    ns: &str,
    home: &str,
    now: i64,
) -> Option<(&'a CatalogOffer, Vec<&'a CatalogOffer>)> {
    let mut seen = HashSet::new();
    let duplicates: HashSet<_> = rows
        .iter()
        .filter(|o| !seen.insert(o.id.as_str()))
        .map(|o| o.id.as_str())
        .collect();
    let unique = rows
        .iter()
        .filter(|o| !duplicates.contains(o.id.as_str()) && active(o, ns, now));
    let base = unique.clone().find(|o| {
        o.id == home
            && (o.offer_type.as_deref() == Some("BASE_GAME")
                || (o.offer_type.as_deref() == Some("OTHERS")
                    && o.categories.iter().any(|c| c.path == "games/edition/base")))
    })?;
    let addons = unique
        .filter(|o| {
            o.offer_type.as_deref() == Some("ADD_ON")
                && o.categories.iter().any(|c| c.path == "addons/durable")
                && o.items
                    .iter()
                    .all(|i| !base.items.iter().any(|b| b.id == i.id))
        })
        .collect();
    Some((base, addons))
}

fn usable(item: &AssetInfo, ns: &str, id: &str) -> bool {
    item.namespace == ns
        && item.id == id
        && item.status.as_deref() == Some("ACTIVE")
        && matches!(item.item_type.as_deref(), None | Some("DURABLE"))
        && !item.entitlement_type.as_deref().is_some_and(consumable)
        && !item
            .categories
            .iter()
            .flatten()
            .any(|c| consumable(&c.path))
}

fn related<'a>(
    ns: &str,
    id: &str,
    bases: &[&'a AssetInfo],
    items: &'a HashMap<String, AssetInfo>,
) -> Option<&'a AssetInfo> {
    // Both directions are useful, but a conflicting parent must never be
    // overridden by an entry in another game's DLC list.
    let mut parent = None;
    let mut item = items.get(id);
    for base in bases {
        for child in base
            .dlc_item_list
            .iter()
            .filter(|c| c.id == id && c.namespace == ns)
        {
            if parent.replace(base.id.as_str()).is_some() || !usable(child, ns, id) {
                return None;
            }
            if let Some(game) = child.main_game_item.as_ref() {
                if game.namespace != ns || game.id != base.id {
                    return None;
                }
            }
            item.get_or_insert(child);
        }
    }
    let item = item.filter(|i| usable(i, ns, id))?;
    if let Some(game) = item.main_game_item.as_ref() {
        if game.namespace != ns
            || !bases.iter().any(|b| b.id == game.id)
            || parent.is_some_and(|p| p != game.id)
        {
            return None;
        }
    } else {
        parent?;
    }
    Some(item)
}

fn assemble(
    ns: &str,
    base: &CatalogOffer,
    offers: &[&CatalogOffer],
    items: &HashMap<String, AssetInfo>,
) -> Option<Vec<Addon>> {
    let bases = base
        .items
        .iter()
        .map(|key| {
            items
                .get(&key.id)
                .filter(|i| usable(i, ns, &key.id) && i.main_game_item.is_none())
        })
        .collect::<Option<Vec<_>>>()?;
    let mut rows = Vec::new();
    for offer in offers {
        let Some(children) = offer
            .items
            .iter()
            .map(|i| related(ns, &i.id, &bases, items))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let Some(title) = label(&serde_json::Value::from(offer.title.as_deref()), 192) else {
            continue;
        };
        let image = children
            .iter()
            .flat_map(|i| i.key_images.iter().flatten())
            .find(|i| {
                matches!(
                    i.type_field.as_str(),
                    "OfferImageWide" | "DieselStoreFrontWide" | "DieselGameBox"
                ) && asset(i.url.as_str(), false)
            })
            .map(|i| i.url.to_string());
        rows.push(Addon {
            namespace: ns.into(),
            id: offer.id.clone(),
            // CatalogOffer has no canonical store mapping.
            slug: String::new(),
            title,
            description: label(&serde_json::Value::from(offer.description.as_deref()), 1800)
                .unwrap_or_default(),
            image,
            season: false,
            items: offer.items.iter().map(|i| i.id.clone()).collect(),
            expires: [base, *offer]
                .into_iter()
                .filter_map(|row| row.expiry_date.as_deref().and_then(date))
                .min(),
        });
        if rows.len() == LIMIT {
            break;
        }
    }
    Some(rows)
}

pub(in crate::epic_product) async fn fetch(
    api: &EpicGames,
    namespace: &str,
    home_offer: &str,
    product: &str,
    country: &str,
) -> Option<(Vec<Addon>, PriceResponse)> {
    if !valid_key(namespace)
        || !valid_key(home_offer)
        || product_slug(product) != Some(product)
        || country.len() != 2
        || !country.bytes().all(|c| c.is_ascii_uppercase())
    {
        return None;
    }
    let mut rows = Vec::new();
    for _ in 0..MAX_PAGES {
        let start = rows.len() as i64;
        let page = api
            .try_catalog_offers(namespace, start, PAGE_SIZE)
            .await
            .ok()?;
        let len = page.elements.len() as i64;
        if len > PAGE_SIZE || page.paging.as_ref().is_some_and(|p| p.start != start) {
            return None;
        }
        rows.extend(page.elements);
        if len == 0
            || page
                .paging
                .map_or(len < PAGE_SIZE, |p| p.total <= start + len)
        {
            break;
        }
    }
    let (base, offers) = select(&rows, namespace, home_offer, crate::library::now() as i64)?;
    if offers.is_empty() {
        return Some((vec![], PriceResponse::default()));
    }
    // Base items go first. Nested DLC metadata can resolve additional offers
    // without extending the two-request budget for reverse parent lookups.
    let mut seen = HashSet::new();
    let query: Vec<_> = base
        .items
        .iter()
        .chain(offers.iter().flat_map(|o| &o.items))
        .filter(|i| seen.insert(i.id.as_str()))
        .take(MAX_ITEMS)
        .map(|i| (namespace, i.id.as_str()))
        .collect();
    // At most two independent batches share the existing catalog timeout.
    let chunks = query.chunks(BULK_SIZE);
    let batches = futures_util::future::try_join_all(
        chunks
            .clone()
            .map(|chunk| api.try_bulk_catalog_items(chunk)),
    )
    .await
    .ok()?;
    let mut items = HashMap::new();
    for (chunk, mut response) in chunks.zip(batches) {
        let mut batch = response.remove(namespace)?;
        for &(_, id) in chunk {
            if let Some(item) = batch.remove(id) {
                items.insert(id.to_owned(), item);
            }
        }
    }
    let addons = assemble(namespace, base, &offers, &items)?;
    if addons.is_empty() {
        return Some((vec![], PriceResponse::default()));
    }
    let ids: Vec<_> = addons.iter().map(|a| a.id.clone()).collect();
    let prices = api.try_offer_prices(namespace, &ids, country).await.ok()?;
    Some((addons, prices))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egs_api::api::types::catalog_offer::{OfferCategory, OfferItem};

    fn offer(id: &str, kind: &str, item: &str) -> CatalogOffer {
        CatalogOffer {
            id: id.into(),
            title: Some(format!("Title {id}")),
            namespace: Some("ns".into()),
            status: Some("ACTIVE".into()),
            offer_type: Some(kind.into()),
            is_code_redemption_only: Some(false),
            effective_date: Some("1970-01-01T00:01:40Z".into()),
            expiry_date: Some("1970-01-01T00:01:41Z".into()),
            categories: vec![OfferCategory {
                path: if kind == "BASE_GAME" {
                    "games/edition/base"
                } else {
                    "addons/durable"
                }
                .into(),
            }],
            items: vec![OfferItem {
                id: item.into(),
                namespace: Some("ns".into()),
            }],
            ..Default::default()
        }
    }

    fn item(id: &str) -> AssetInfo {
        AssetInfo {
            id: id.into(),
            namespace: "ns".into(),
            status: Some("ACTIVE".into()),
            item_type: Some("DURABLE".into()),
            ..Default::default()
        }
    }

    #[test]
    fn requires_exact_live_base_and_unique_durable_addons() {
        let base = offer("home", "BASE_GAME", "game");
        let dlc = offer("pack", "ADD_ON", "extra");
        let mut rows = vec![base.clone(), dlc.clone()];
        assert!(select(&rows, "ns", "pack", 100).is_none());
        assert!(select(&rows, "other", "home", 100).is_none());
        assert!(select(&rows, "ns", "home", 99).is_none());
        assert!(select(&rows, "ns", "home", 101).is_none());
        assert_eq!(select(&rows, "ns", "home", 100).unwrap().1.len(), 1);
        rows.push(dlc.clone());
        assert!(select(&rows, "ns", "home", 100).unwrap().1.is_empty());
        rows.push(base.clone());
        assert!(select(&rows, "ns", "home", 100).is_none());
        for invalid in [
            CatalogOffer {
                expiry_date: Some("invalid".into()),
                ..dlc.clone()
            },
            CatalogOffer {
                is_code_redemption_only: Some(true),
                ..dlc.clone()
            },
            CatalogOffer {
                status: Some("INACTIVE".into()),
                ..dlc.clone()
            },
            CatalogOffer {
                categories: vec![],
                ..dlc.clone()
            },
            offer("pack", "EDITION", "extra"),
            offer("pack", "ADD_ON", "game"),
            CatalogOffer {
                items: vec![OfferItem {
                    namespace: Some("other".into()),
                    id: "extra".into(),
                }],
                ..dlc.clone()
            },
            CatalogOffer {
                categories: vec![
                    dlc.categories[0].clone(),
                    OfferCategory {
                        path: "addons/virtualcurrency".into(),
                    },
                ],
                ..dlc.clone()
            },
        ] {
            assert!(select(&[base.clone(), invalid], "ns", "home", 100)
                .unwrap()
                .1
                .is_empty());
        }
    }

    #[test]
    fn every_item_must_be_related_to_this_game_in_either_direction() {
        let base = offer("home", "BASE_GAME", "game");
        let mut dlc = offer("pack", "ADD_ON", "extra");
        dlc.items.push(OfferItem {
            namespace: Some("ns".into()),
            id: "bonus".into(),
        });
        let game = AssetInfo {
            dlc_item_list: vec![item("extra")],
            ..item("game")
        };
        let mut items = HashMap::from([
            ("game".to_owned(), game),
            ("bonus".to_owned(), item("bonus")),
        ]);
        let resolve =
            |map: &HashMap<String, AssetInfo>| assemble("ns", &base, &[&dlc], map).unwrap();
        assert!(resolve(&items).is_empty());
        items.get_mut("bonus").unwrap().main_game_item = Box::new(Some(item("game")));
        let addons = resolve(&items);
        assert_eq!(addons.len(), 1);
        assert_eq!(addons[0].id, "pack");
        assert_eq!(addons[0].items, ["extra", "bonus"]);
        assert!(addons[0].slug.is_empty());
        assert!(addons[0].valid_at(100));
        assert!(!addons[0].valid_at(101));
        for invalid in [
            AssetInfo {
                main_game_item: Box::new(Some(item("sibling"))),
                ..item("extra")
            },
            AssetInfo {
                namespace: "other".into(),
                ..item("extra")
            },
            AssetInfo {
                item_type: Some("CONSUMABLE".into()),
                ..item("extra")
            },
            AssetInfo {
                entitlement_type: Some("VIRTUAL_CURRENCY".into()),
                ..item("extra")
            },
            AssetInfo {
                status: Some("INACTIVE".into()),
                ..item("extra")
            },
            item("different"),
        ] {
            items.insert("extra".into(), invalid);
            assert!(resolve(&items).is_empty());
        }
        items.remove("game");
        assert!(assemble("ns", &base, &[&dlc], &items).is_none());
    }
}
