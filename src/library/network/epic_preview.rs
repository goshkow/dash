//! Regional browsing fallback. Only a fresh layout can supply a price or a sale.
use super::*;

pub(super) const HOST: &str = "store-site-backend-static.ak.epicgames.com";
const MAX_AGE: u64 = 3 * 86400;

pub(super) fn load(path: &str) -> Option<Value> {
    let key = document_key(HOST, path);
    let file = data_path().join("store-v2").join(format!("{key:x}.json"));
    load_at(&file, path, now())
}

fn load_at(file: &Path, path: &str, at: u64) -> Option<Value> {
    let stamp = document_stamp(file)?;
    if at.checked_sub(stamp)? >= MAX_AGE || document_fresh(HOST, path, stamp, at) {
        return None;
    }
    // Read before taking the shared network lock: a simultaneous detail page
    // may already be fetching the replacement. Writers persist atomically.
    read_document(file, HOST, path)
}

pub(super) fn combine(
    base: &Storefront,
    data: &Value,
    interests: &HashMap<String, i32>,
    seeds: &[crate::epic_recommendations::Seed],
) -> Option<Storefront> {
    let mut page = base.clone();
    page.epic_promos(data, interests);
    if page.epic_sales.is_empty() {
        return None;
    }
    page.epic_incomplete = true;
    page.epic_prices.clear();
    page.epic_original.clear();
    page.epic_free_rank.clear();
    page.events.clear();
    page.event_art = None;
    for row in &mut page.epic_sales {
        row.offer.sale = 0;
        row.offer.cost = "Уточнить цену".into();
    }
    page.epic_reasons = crate::epic_recommendations::rank(data, seeds, &mut page.epic_sales);
    Some(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    fn offer(title: &str) -> Value {
        json!({
            "title":title,"id":title,"namespace":"ns","productSlug":"demo",
            "status":"ACTIVE","offerType":"BASE_GAME","items":[{"id":"base"}],
            "price":{"totalPrice":{"currencyCode":"USD","discountPrice":400,"originalPrice":800,"fmtPrice":{"discountPrice":"$4","originalPrice":"$8"}}},
            "keyImages":[{"type":"OfferImageWide","url":"https://cdn1.epicgames.com/test.jpg"}]
        })
    }

    fn layout(item: Value) -> Value {
        json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
            {"id":"games-on-sale","offers":[{"offer":item}]}
        ]}}}})
    }

    #[test]
    fn only_a_recent_complete_layout_from_the_requested_market_can_preview() {
        let path = "/storefrontLayout?locale=ru&country=US";
        assert_ne!(
            document_key(HOST, path),
            document_key(HOST, "/storefrontLayout?locale=ru&country=CA")
        );
        let file = tempfile::NamedTempFile::new().unwrap();
        let data = layout(offer("Amber"));
        assert!(!cacheable_document(
            HOST,
            "/storefrontLayout?country=UA",
            &data
        ));
        let mut local = data.clone();
        local["data"]["Storefront"]["storefrontModulesPaginated"]["modules"][0]["offers"][0]
            ["offer"]["price"]["totalPrice"]["currencyCode"] = json!("UAH");
        assert!(cacheable_document(
            HOST,
            "/storefrontLayout?country=UA",
            &local
        ));
        assert!(!cacheable_document(HOST, path, &local));
        fs::write(file.path(), data.to_string()).unwrap();
        let stamp = document_stamp(file.path()).unwrap();
        assert!(load_at(file.path(), path, stamp - 1).is_none());
        assert_eq!(load_at(file.path(), path, stamp + 7200), Some(data.clone()));
        assert!(load_at(file.path(), path, stamp + MAX_AGE).is_none());
        let mut bad = data;
        bad["errors"] = json!([{"message":"incomplete"}]);
        fs::write(file.path(), bad.to_string()).unwrap();
        assert!(load_at(file.path(), path, stamp + 9000).is_none());
    }

    #[test]
    fn one_epic_timeout_keeps_other_regional_offers_live_without_caching_the_reply() {
        let mut data = layout(offer("Quartz"));
        let offers =
            &mut data["data"]["Storefront"]["storefrontModulesPaginated"]["modules"][0]["offers"];
        offers
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"missing","offer":null}));
        data["errors"] = json!([{
            "message":"OfferRes/offer: timeout of 2000ms exceeded","status":200,
            "path":["Storefront","storefrontModulesPaginated","modules",0,"offers",1,"offer"]
        }]);
        assert!(epic_layout_usable(&data, "us"));
        assert!(!epic_layout_usable(&data, "ua"));
        assert!(!cacheable_document(
            HOST,
            "/storefrontLayout?country=US",
            &data
        ));
        let mut market = Region::test_market("us");
        market.restrict(false, true);
        let page = merge_catalog(
            market,
            &HashMap::new(),
            &[],
            [
                CatalogUpdate::EpicPreview(layout(offer("Amber"))),
                CatalogUpdate::Epic(Some(data.clone())),
            ],
            |_| {},
        );
        assert!(page.epic_incomplete);
        assert_eq!(page.epic_sales.len(), 1);
        assert_eq!(page.epic_prices["quartz"].label, "$4");
        assert_eq!(page.epic_original["quartz"], "$8");
        assert_eq!(page.epic_sales[0].offer.sale, 50);
        for (index, value) in [
            (0usize, json!("Other")),
            (3, json!(1)),
            (5, json!(0)),
            (5, json!(2)),
            (5, json!("1")),
            (6, json!("price")),
        ] {
            let mut bad = data.clone();
            bad["errors"][0]["path"][index] = value;
            assert!(!epic_layout_usable(&bad, "us"));
        }
        let mut bad = data.clone();
        bad["errors"]
            .as_array_mut()
            .unwrap()
            .push(json!({"message":"Pricing failed"}));
        assert!(!epic_layout_usable(&bad, "us"));
        data["data"]["Storefront"]["storefrontModulesPaginated"]["modules"][0]["offers"][1] =
            json!({});
        assert!(!epic_layout_usable(&data, "us"));
    }

    #[test]
    fn offline_preview_never_invents_a_discount_and_live_data_replaces_it() {
        let mut market = Region::test_market("us");
        market.restrict(false, true);
        let mut partial = layout(offer("Quartz"));
        partial["errors"] = json!([{"message":"upstream"}]);
        let empty = json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[{"id":"sale"}]}}}});
        assert!(!cacheable_document(
            HOST,
            "/storefrontLayout?country=US",
            &empty
        ));
        for (incoming, live) in [
            (None, false),
            (Some(empty), false),
            (Some(partial), false),
            (Some(layout(offer("Quartz"))), true),
        ] {
            let updates = [
                CatalogUpdate::EpicPreview(layout(offer("Amber"))),
                CatalogUpdate::EpicGifts(vec![], None),
                CatalogUpdate::Epic(incoming),
            ];
            let frames = std::cell::Cell::new(0);
            let final_page = merge_catalog(market, &HashMap::new(), &[], updates, |p| {
                frames.set(frames.get() + 1);
                assert!(
                    p.epic_incomplete && p.epic_prices.is_empty() && p.epic_original.is_empty()
                );
                assert_eq!(p.epic_sales[0].offer.name, "Amber");
                assert_eq!(p.epic_sales[0].offer.cost, "Уточнить цену");
                assert_eq!(p.epic_sales[0].offer.sale, 0);
            });
            assert_eq!(frames.get(), 1);
            assert_eq!(final_page.epic_sales.len(), 1);
            assert_eq!(final_page.epic_incomplete, !live);
            assert_eq!(final_page.epic_prices.len(), usize::from(live));
            assert_eq!(
                final_page.epic_sales[0].offer.name,
                if live { "Quartz" } else { "Amber" }
            );
        }
    }

    #[test]
    fn expired_regular_offer_and_malformed_restrictions_cannot_be_quoted() {
        let load = |item: Value| {
            let mut page = Storefront {
                region: Region::test_market("us"),
                ..Default::default()
            };
            page.epic_promos(&layout(item), &HashMap::new());
            page
        };
        let mut game = offer("Quartz");
        game["price"]["totalPrice"]["originalPrice"] = json!(400);
        game["expiryDate"] = json!("2099-01-03T00:00:00Z");
        let mut page = load(game.clone());
        let end = page.epic_prices["quartz"].ends.unwrap();
        page.refresh_offers(end);
        assert!(page.epic_prices.is_empty());
        assert_eq!(page.epic_sales[0].offer.cost, "Уточнить");
        game["countriesBlacklist"] = json!(["CA", null]);
        assert!(load(game.clone()).epic_prices.is_empty());
        game["countriesBlacklist"] = json!([]);
        game["effectiveDate"] = json!("2099-01-01T00:00:00Z");
        assert!(load(game).epic_prices.is_empty());
    }
}
