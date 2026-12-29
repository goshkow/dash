use super::*;
use serde_json::json;

fn sample() -> Value {
    json!({"_slug":"example","namespace":"series","pages":[
        {"type":"productHome","offer":{"id":"base","namespace":"series","hasOffer":true},
         "data":{"dlc":{"dlc":[{"offerId":"pack","type":"season","namespace":"series","slug":"product/example/pass","title":"Сезонный пропуск"}]}}},
        {"type":"addon","_slug":"pass","offer":{"id":"pack","namespace":"series","hasOffer":true},"item":{"hasItem":true,"namespace":"series","catalogId":"right"}}
    ]})
}

fn extract(root: &Value) -> Vec<Addon> {
    declared(root, &root["pages"][0], "UA")
}

#[test]
fn declared_offers_check_both_ends_and_original_license_ids() {
    let root = sample();
    let rows = extract(&root);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].slug, "example--pass");
    assert_eq!(rows[0].items, ["right"]);
    assert!(rows[0].season);
    for (key, value) in [
        ("slug", json!("product/another/pass")),
        ("slug", json!("p/example--../pass")),
        ("namespace", json!("other")),
        ("regionBlock", json!(["UA"])),
        ("type", json!("edition")),
    ] {
        let mut bad = root.clone();
        bad["pages"][0]["data"]["dlc"]["dlc"][0][key] = value;
        assert!(extract(&bad).is_empty(), "{key}");
    }
    for (key, value) in [
        ("namespace", json!("other")),
        ("type", json!("edition")),
        ("hasOffer", json!(false)),
        ("id", json!("other")),
    ] {
        let mut bad = root.clone();
        bad["pages"][1]["offer"][key] = value;
        assert!(extract(&bad).is_empty(), "{key}");
    }
    let mut bad = root.clone();
    bad["pages"][0]["data"]["dlc"]["dlc"]
        .as_array_mut()
        .unwrap()
        .push(root["pages"][0]["data"]["dlc"]["dlc"][0].clone());
    assert!(extract(&bad).is_empty());
}

fn regional_sample() -> Value {
    json!({"offerType":"ADD_ON","status":"ACTIVE","namespace":"series","id":"pass","title":"Pass",
        "catalogNs":{"mappings":[{"pageType":"productHome","pageSlug":"sample"}]},
        "offerMappings":[{"pageType":"offer","pageSlug":"sample--pass"}],
        "categories":[{"path":"addons/durable"}],"items":[{"namespace":"series","id":"right"}]})
}

#[test]
fn regional_addons_are_not_base_games_or_in_game_currency() {
    let row = regional_sample();
    let valid = regional_item(&row, "UA").unwrap();
    assert_eq!(valid.item.items, ["right"]);
    assert_eq!(valid.item.expires, None);
    for (key, value) in [
        ("status", json!("INACTIVE")),
        ("isCodeRedemptionOnly", json!(true)),
        ("expiryDate", json!("2001-01-01T00:00:00Z")),
        ("expiryDate", json!("invalid")),
        ("effectiveDate", json!("2099-01-01T00:00:00Z")),
        ("offerType", json!("EDITION")),
        ("items", json!([{"id":"right","namespace":"else"}])),
        ("categories", json!([{"path":"addons/consumable"}])),
        (
            "categories",
            json!([{"path":"addons/durable"},{"path":"addons/virtualcurrency"}]),
        ),
        (
            "categories",
            json!([{"path":"addons/durable"},{"path":"addons/Consumable"}]),
        ),
        (
            "offerMappings",
            json!([{"pageType":"offer","pageSlug":"other--pass"}]),
        ),
    ] {
        let mut bad = row.clone();
        bad[key] = value;
        assert!(regional_item(&bad, "UA").is_none(), "{key}");
    }
}

#[test]
fn regional_addon_cannot_outlive_its_offer_or_sale_in_a_warm_cache() {
    let mut row = regional_sample();
    row["expiryDate"] = json!("2090-01-01T00:00:00Z");
    let end = super::super::timestamp(&row["expiryDate"]).unwrap();
    let listing = regional_item(&row, "UA").unwrap();
    assert!(listing.item.valid_at(end - 1));
    assert!(!listing.item.valid_at(end));
    row["price"] = json!({"lineOffers":[{"appliedRules":[{"endDate":"2099-01-01T00:00:00Z"}]}]});
    assert_eq!(regional_item(&row, "UA").unwrap().item.expires, Some(end));
    row["price"]["lineOffers"][0]["appliedRules"][0]["endDate"] = json!("2080-01-01T00:00:00Z");
    assert_eq!(
        regional_item(&row, "UA").unwrap().item.expires,
        super::super::sale_end(&row)
    );

    let cache = CatalogCache::default();
    *cache.current.lock().unwrap() = Some(super::super::Catalog {
        country: "UA".into(),
        fetched: std::time::Instant::now(),
        incomplete: false,
        offers: Default::default(),
        addons: vec![listing],
    });
    let load = || {
        let mut facts = Facts {
            prices: super::super::prices::Prices::new(&sample()["pages"][0], "UA", &[], "sample"),
            ..Default::default()
        };
        facts.attach_addons(&cache, "sample", "UA");
        facts.addons
    };
    assert_eq!(load()[0].expires, Some(end));
    cache.current.lock().unwrap().as_mut().unwrap().addons[0]
        .item
        .expires = Some(crate::library::now() as i64);
    assert!(load().is_empty());
}

#[test]
#[ignore = "Read public Epic CMS and regional layout fixtures, no account"]
fn local_epic_store_addons() {
    let dir = std::path::PathBuf::from(std::env::var_os("DASH_ADDONS_FIXTURES").unwrap());
    let read = |key: &str| {
        serde_json::from_slice::<Value>(&std::fs::read(dir.join(format!("{key}.json"))).unwrap())
            .unwrap()
    };
    let cache = CatalogCache::default();
    let layout = read("layout");
    let offers = regional(&layout, "UA");
    assert!(offers.iter().any(|a| a.item.slug.starts_with("fortnite--")));
    cache.remember("UA", &layout);
    for (slug, count) in [
        ("control", 3),
        ("snowrunner", 10),
        ("cyberpunk-2077", 0),
        ("alan-wake-2", 0),
    ] {
        let root = read(slug);
        let mut facts = super::super::parse(slug, &root, cache.cached(slug, "UA").flatten(), "UA")
            .unwrap()
            .epic_facts
            .unwrap();
        facts.prices.apply_catalog(&cache);
        facts.attach_addons(&cache, slug, "UA");
        assert_eq!(facts.addons.len(), count, "{slug}");
        for a in &facts.addons {
            assert!(
                slug_matches(slug, &a.slug) && a.image.is_some(),
                "{}",
                a.slug
            );
            assert!(facts.prices.wishlist_offer(&a.slug, "UA").is_none());
        }
    }
}
