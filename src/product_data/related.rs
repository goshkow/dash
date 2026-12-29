//! Public Steam discovery. Only StoreBrowse supplies names, art and prices.
use super::{
    asset, json, number, plain, rows, service_path, storefront_get, text, Value, API, STORE,
};
use crate::{
    free_license::Offer,
    library::{self, network},
    model::recommendation_key,
};
use std::{collections::HashSet, thread};

#[derive(Clone, Debug, Default)]
pub struct Related {
    app: u32,
    market: String,
    overview: Value,
    franchise: String,
    bundle: Option<u32>,
    pub sale_end: Option<u64>,
    pub heading: String,
    pub series: Vec<Card>,
    pub similar: Vec<Card>,
}

#[derive(Clone, Debug, Default)]
pub struct Card {
    pub app: u32,
    pub title: String,
    pub header: String,
    price: String,
    expires: Option<u64>,
}

impl Related {
    pub fn title(&self, id: u32) -> Option<String> {
        self.series
            .iter()
            .chain(&self.similar)
            .find(|card| card.app == id)
            .map(|card| card.title.clone())
    }
}

impl Card {
    pub fn price(&self, now: u64) -> &str {
        if self.expires.is_some_and(|t| t <= now) {
            ""
        } else {
            &self.price
        }
    }
}

fn id(v: &Value) -> Option<u32> {
    u32::try_from(number(v)?)
        .ok()
        .filter(|n| !matches!(*n, 0 | u32::MAX))
}

fn discount_end(option: &Value) -> Option<u64> {
    rows(&option["active_discounts"])
        .filter_map(|d| number(&d["discount_end_date"]))
        .min()
}

fn franchises(item: &Value) -> impl Iterator<Item = &str> {
    rows(&item["basic_info"]["franchises"])
        .map(|f| text(&f["name"]))
        .filter(|s| !s.is_empty() && s.len() <= 180)
}

pub fn parse(app: u32, game: &Value, browse: &Value, cc: &str) -> Related {
    if matches!(app, 0 | u32::MAX)
        || game.get("steam_appid").is_some_and(|v| *v != app)
        || browse.get("appid").is_some_and(|v| *v != app)
        || cc.len() != 2
        || !cc.bytes().all(|c| c.is_ascii_alphabetic())
    {
        return Related::default();
    }
    let best = &browse["best_purchase_option"];
    Related {
        app,
        market: cc.to_ascii_lowercase(),
        overview: game["price_overview"].clone(),
        franchise: franchises(browse).next().unwrap_or_default().into(),
        bundle: rows(&browse["purchase_options"])
            .filter(|p| matches!(number(&p["included_game_count"]), Some(2..=40)))
            .find_map(|p| id(&p["bundleid"])),
        sale_end: discount_end(best)
            .filter(|_| matches!(number(&best["discount_pct"]), Some(1..=99))),
        ..Related::default()
    }
}

// Scope IDs to the source game's released recommendations. The same document
// also contains demos, upcoming games, top sellers and unrelated navigation.
fn released_ids(app: u32, html: &str) -> Vec<u32> {
    let Some((head, list)) = html.split_once(r#"id="released""#) else {
        return vec![];
    };
    if !head
        .split_once(r#"class="header_image""#)
        .and_then(|(_, s)| s.split_once('>'))
        .is_some_and(|(attrs, _)| attrs.contains(&format!(r#"data-ds-appid="{app}""#)))
    {
        return vec![];
    }
    list.split("similar_grid_ctn")
        .next()
        .unwrap_or_default()
        .split(r#"class="similar_grid_capsule""#)
        .skip(1)
        .filter_map(|tag| {
            let (attrs, _) = tag.split_once('>')?;
            attrs
                .split_once(r#"data-ds-appid=""#)?
                .1
                .split_once('"')?
                .0
                .parse()
                .ok()
        })
        .filter(|&n| n != 0 && n != app && n < u32::MAX)
        .take(14)
        .collect()
}

fn series_ids(franchise: &str, cc: &str) -> Vec<u32> {
    if franchise.is_empty() {
        return vec![];
    }
    let query = url::form_urlencoded::byte_serialize(franchise.as_bytes()).collect::<String>();
    let path = format!("/search/results/?query&start=0&count=12&franchise={query}&category1=998&cc={cc}&l=russian&json=1");
    let Some(data) = storefront_get(STORE, &path) else {
        return vec![];
    };
    rows(&data["items"])
        .take(12)
        .filter_map(|item| {
            text(&item["logo"])
                .split_once("/apps/")?
                .1
                .split_once('/')?
                .0
                .parse()
                .ok()
        })
        .collect()
}

// A bundle is evidence of membership, never evidence of a shared franchise.
fn bundle_members(app: u32, bundle: u32, item: &Value) -> Option<(String, Vec<u32>)> {
    let title = plain(&item["name"]);
    let apps: Vec<_> = rows(&item["included_appids"]).filter_map(id).collect();
    (item["item_type"] == 2
        && item["success"] == 1
        && item["id"] == bundle
        && item["visible"] == true
        && !title.is_empty()
        && apps.contains(&app))
    .then_some((title, apps))
}

fn bundle_games(app: u32, bundle: u32, cc: &str) -> Option<(String, Vec<u32>)> {
    let request = json!({"ids":[{"bundleid":bundle}],
        "context":{"language":"russian","country_code":cc.to_ascii_uppercase()},
        "data_request":{"include_included_items":true}});
    let data = storefront_get(API, &service_path("IStoreBrowseService/GetItems", &request))?;
    bundle_members(app, bundle, &data["response"]["store_items"][0])
}

fn card(app: u32, item: &Value, source: &Related) -> Option<Card> {
    let title = plain(&item["name"]);
    if matches!(app, 0 | u32::MAX)
        || item["id"] != app
        || item["appid"] != app
        || item["item_type"] != 0
        || item["type"] != 0
        || item["visible"] != true
        || item["success"] != 1
        || number(&item["parent_appid"]).is_some_and(|parent| parent != 0)
        || item["is_playtest"] == true
        || item["is_demo"] == true
        || item["is_coming_soon"] == true
        || item["release"]["is_coming_soon"] == true
        || number(&item["release"]["steam_release_date"]).is_some_and(|t| t > library::now())
        || rows(&item["content_descriptorids"]).any(|n| *n == 3 || *n == 4)
        || title.is_empty()
        || title.len() > 512
        || recommendation_key(&title).is_empty()
    {
        return None;
    }
    let art = &item["assets"];
    let file = ["header_2x", "header"]
        .iter()
        .map(|&field| text(&art[field]))
        .find(|s| !s.is_empty())?;
    let path = text(&art["asset_url_format"]).replace("${FILENAME}", file);
    if file.is_empty() || !path.starts_with(&format!("steam/apps/{app}/")) {
        return None;
    }
    let header = asset(&path);
    if header.is_empty() {
        return None;
    }
    let best = &item["best_purchase_option"];
    let (price, expires) = match crate::free_license::offer(item, app, library::now()) {
        Some(Offer::Giveaway { ends, .. }) => ("Бесплатно".into(), Some(ends)),
        Some(Offer::FreeGame) => ("Бесплатно".into(), None),
        None if item["is_free"] != true
            && id(&best["packageid"]).is_some()
            && id(&best["bundleid"]).is_none()
            && best["must_purchase_as_set"] != true
            && best["recurrence_info"].is_null()
            && best["is_free_to_keep"] != true
            && number(&best["discount_pct"]).unwrap_or(0) < 100 =>
        {
            let price = super::editions::amount(
                &source.market,
                &source.overview,
                text(&best["currency_code"]),
                &best["final_price_in_cents"],
                text(&best["formatted_final_price"]),
            );
            (price.unwrap_or_default(), discount_end(best))
        }
        None => (String::new(), None),
    };
    Some(Card {
        app,
        title,
        header,
        price,
        expires,
    })
}

/// Run on the optional discovery worker after the product itself is visible.
pub fn enrich(app: u32, cc: &str, related: &Related) -> Related {
    if app == 0 || related.app != app || !cc.eq_ignore_ascii_case(&related.market) {
        return Related::default();
    }
    let (similar, series, bundle) = thread::scope(|s| {
        let more = s.spawn(|| network::similar_ids(app, cc, |html| released_ids(app, html)));
        let series = series_ids(&related.franchise, cc);
        let bundle = if series.iter().any(|&id| id != app) {
            None
        } else {
            related.bundle.and_then(|id| bundle_games(app, id, cc))
        };
        (more.join().unwrap_or_default(), series, bundle)
    });
    let (name, members) = bundle.unwrap_or_default();
    let mut ids = vec![];
    for &id in series.iter().chain(members.iter().take(12)).chain(&similar) {
        if id != app && id > 0 && id < u32::MAX && !ids.contains(&id) {
            ids.push(id);
        }
    }
    let items = network::browse_items(&ids, cc);
    let mut result = related.clone();
    result.series.clear();
    result.similar.clear();
    result.heading = if !name.is_empty() {
        format!("Ещё в комплекте «{name}»")
    } else {
        format!("Другие игры серии {}", related.franchise)
    };
    let mut seen = HashSet::new();
    for id in ids {
        let Some(item) = items.iter().find(|row| row["appid"] == id) else {
            continue;
        };
        let in_series = if !name.is_empty() {
            members.contains(&id)
        } else {
            franchises(item).any(|s| s.eq_ignore_ascii_case(&related.franchise))
        };
        if !in_series && !similar.contains(&id) {
            continue;
        }
        let Some(card) = card(id, item, related) else {
            continue;
        };
        if !seen.insert(recommendation_key(&card.title)) {
            continue;
        }
        if in_series {
            result.series.push(card);
        } else {
            result.similar.push(card);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_stay_in_the_source_apps_released_grid() {
        let html = r#"<a class="header_image" data-ds-appid="20"></a>
            <div class="similar_grid_ctn" id="released">
              <a class="similar_grid_capsule" data-ds-appid="20"></a>
              <a class="similar_grid_capsule" data-ds-appid="45"></a>
              <a data-ds-appid="99"></a>
            </div><div class="similar_grid_ctn" id="comingsoon">
              <a class="similar_grid_capsule" data-ds-appid="63"></a>"#;
        assert_eq!(released_ids(20, html), [45]);
        assert!(released_ids(7, html).is_empty());
        assert!(released_ids(20, "<div>offline</div>").is_empty());
    }

    #[test]
    fn bundles_require_membership_and_products_keep_their_market() {
        let bundle = json!({"item_type":2, "id":12, "success":1, "name":"Pair", "visible":true,
            "included_appids":[20,45]});
        assert_eq!(
            bundle_members(20, 12, &bundle),
            Some(("Pair".into(), vec![20, 45]))
        );
        assert!(bundle_members(7, 12, &bundle).is_none());
        assert!(bundle_members(20, 13, &bundle).is_none());
        let source = json!({"appid":20,"basic_info":{"franchises":[{"name":"Series"}]}});
        let related = parse(20, &Value::Null, &source, "ua");
        assert_eq!(related.franchise, "Series");
        assert_eq!(enrich(20, "us", &related).app, 0);
        assert_eq!(enrich(21, "ua", &related).app, 0);
    }

    #[test]
    fn only_visible_games_show_with_their_own_valid_regional_offer() {
        let mut row = json!({"appid":45, "id":45, "type":0, "item_type":0, "success":1,
            "visible":true, "name":"Game &amp; More",
            "assets":{"header":"header.jpg","asset_url_format":"steam/apps/45/${FILENAME}"},
            "best_purchase_option":{"packageid":3,"final_price_in_cents":"7500",
                "formatted_final_price":"75₴","active_discounts":[{"discount_end_date":300}]}});
        let source = parse(20, &Value::Null, &Value::Null, "ua");
        let item = card(45, &row, &source).unwrap();
        assert_eq!(item.title, "Game & More");
        assert!(item.header.ends_with("/header.jpg"));
        row["assets"]["header_2x"] = json!("version/header_2x.jpg");
        assert!(card(45, &row, &source)
            .unwrap()
            .header
            .ends_with("/version/header_2x.jpg"));
        assert_eq!(item.price(299), "75 ₴");
        assert_eq!(item.price(300), "");
        assert!(card(46, &row, &source).is_none());
        row["best_purchase_option"]["formatted_final_price"] = json!("$75");
        assert_eq!(card(45, &row, &source).unwrap().price(100), "");
        for (field, value) in [
            ("type", json!(1)),
            ("is_demo", json!(true)),
            ("visible", json!(false)),
            ("content_descriptorids", json!([4])),
        ] {
            let mut hidden = row.clone();
            hidden[field] = value;
            assert!(card(45, &hidden, &source).is_none());
        }
    }

    #[test]
    #[ignore = "Read-only regional Steam recommendations and franchises"]
    fn live_half_life_series_and_similar_games() {
        let item = super::super::browse(220, "ua").unwrap();
        let related = enrich(220, "ua", &parse(220, &Value::Null, &item, "ua"));
        assert!(!related.series.is_empty() && !related.similar.is_empty());
        assert!(related.title(220).is_none());
        assert!(related
            .series
            .iter()
            .chain(&related.similar)
            .any(|c| c.price(library::now()).contains('₴')));
    }
}
