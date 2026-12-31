use super::{
    art, epic_icon, epic_image, epic_items, epic_poster, epic_region_allowed, epic_wide,
    giveaway_end, text, FreeGame, PathBuf, Region, Store, Value,
};

fn reveal(item: &Value, at: u64) -> Option<u64> {
    item["promotions"]["upcomingPromotionalOffers"]
        .as_array()?
        .iter()
        .flat_map(|group| group["promotionalOffers"].as_array().into_iter().flatten())
        .filter_map(|sale| {
            let start = text(&sale["startDate"]).parse::<jiff::Timestamp>().ok()?;
            u64::try_from(start.as_second()).ok().filter(|&t| t > at)
        })
        .min()
}

pub(super) fn load(
    feed: &Value,
    region: Region,
    clock: impl Fn() -> u64,
    picture: impl Fn(&str) -> Option<PathBuf> + Sync,
    steam_id: impl Fn(&str) -> u32,
) -> (Vec<FreeGame>, Option<(u64, Option<PathBuf>)>) {
    let at = clock();
    let cc = region.epic();
    let mut mystery: Option<(u64, &Value)> = None;
    let mut games = Vec::new();
    let mut images = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in feed["data"]["Catalog"]["searchStore"]["elements"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let title = text(&item["title"]).trim();
        if title.is_empty()
            || !epic_region_allowed(item, cc)
            || item["isCodeRedemptionOnly"] == true
            || item.get("status").is_some_and(|s| s != "ACTIVE")
        {
            continue;
        }
        // A live giveaway takes precedence over teaser text in a game's title.
        let Some(ends) = giveaway_end(item, at) else {
            if title.to_ascii_lowercase().contains("mystery") || title.contains("Тайная") {
                if let Some(start) = reveal(item, at) {
                    if mystery.is_none_or(|(best, _)| start < best) {
                        mystery = Some((start, item));
                    }
                }
            }
            continue;
        };
        let slug = item["productSlug"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| text(&item["offerMappings"][0]["pageSlug"]))
            .trim_end_matches("/home");
        if slug.is_empty()
            || !slug
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            continue;
        }
        // A shared page alone cannot identify the license or distinguish editions.
        let items = epic_items(item);
        if !items.is_empty() && !seen.insert((slug.to_ascii_lowercase(), items.clone(), ends)) {
            continue;
        }
        images.push((item, None));
        games.push(FreeGame {
            epic_items: items,
            steam: 0,
            ends,
            title: title.into(),
            url: format!("https://store.epicgames.com/ru/p/{slug}"),
            image: None,
        });
    }

    // At most two image requests and one Steam lookup, regardless of feed size.
    // Write each picture to its feed position even if another download finishes first.
    let fill = |batch: &mut [(&Value, Option<PathBuf>)]| {
        for (item, path) in batch {
            *path = epic_wide(item).chain(epic_poster(item)).find_map(&picture);
        }
    };
    let mut upcoming = None;
    let next = || {
        mystery.map(|(start, item)| (start, epic_image(item, "OfferImageWide").and_then(&picture)))
    };
    std::thread::scope(|scope| {
        let mid = images.len().div_ceil(2);
        let (first, rest) = images.split_at_mut(mid);
        if !rest.is_empty() || mystery.is_some() {
            let slot = &mut upcoming;
            scope.spawn(move || {
                *slot = next();
                fill(rest);
            });
        }
        if region.includes(Store::Steam) && !games.is_empty() {
            scope.spawn(move || fill(first));
            for game in &mut games {
                game.steam = steam_id(&game.title);
            }
        } else {
            fill(first);
        }
    });

    let at = clock();
    for (game, (item, image)) in games.iter_mut().zip(images) {
        if game.ends <= at {
            continue;
        }
        game.image = image;
        if game.steam != 0 {
            art::register(format!("steam-{}", game.steam), Default::default());
        } else if let Some(icon) = epic_icon(item) {
            let slug = game.url.rsplit('/').next().unwrap_or_default();
            art::remember_epic_icon(&format!("epic-free-{slug}"), icon);
        }
    }
    games.retain(|game| game.ends > at);
    (games, upcoming.filter(|&(start, _)| start > at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const START: u64 = 1_704_067_200; // 2024-01-01 UTC

    fn game(title: &str, item: &str) -> Value {
        json!({
            "title":title,"productSlug":"orbit/home","namespace":"ns","items":[{"id":item}],
            "keyImages":[{"type":"OfferImageWide","url":format!("https://cdn1.epicgames.com/{item}")}],
            "price":{"totalPrice":{"discountPrice":0}},
            "promotions":{"promotionalOffers":[{"promotionalOffers":[{
                "startDate":"2024-01-01T00:00:00Z","endDate":"2024-01-02T00:00:00Z",
                "discountSetting":{"discountPercentage":0}
            }]}]}
        })
    }

    fn mystery(start: &str, image: &str) -> Value {
        json!({
            "title":"Тайная игра",
            "keyImages":[{"type":"OfferImageWide","url":format!("https://cdn1.epicgames.com/{image}")}],
            "promotions":{"upcomingPromotionalOffers":[{"promotionalOffers":[
                {"startDate":"2020-01-01T00:00:00Z"},{"startDate":start}
            ]}]}
        })
    }

    #[test]
    fn active_giveaways_are_not_teasers_even_when_their_titles_match() {
        let mut expired = game("Expired", "expired");
        expired["promotions"]["promotionalOffers"][0]["promotionalOffers"][0]["endDate"] =
            json!("1969-12-31T23:59:59Z");
        let feed = json!({"data":{"Catalog":{"searchStore":{"elements":[
            game("Mystery Manor", "one"), game("Тайная комната", "two"), expired,
            mystery("2024-01-03T00:00:00Z", "next")
        ]}}}});
        let (games, upcoming) = load(&feed, Region::test_market("us"), || START, |_| None, |_| 0);
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].title, "Mystery Manor");
        assert_eq!(games[1].title, "Тайная комната");
        assert_eq!(upcoming, Some((START + 172800, None)));
    }

    #[test]
    fn epic_only_preserves_license_order_and_fetches_only_the_next_reveal() {
        let mut region = Region::test_market("ua");
        region.restrict(false, true);
        let mut blocked = game("Blocked", "blocked");
        blocked["countriesBlacklist"] = json!(["UA"]);
        let mut paid = game("Paid", "paid");
        paid["price"]["totalPrice"]["discountPrice"] = json!(900);
        let feed = json!({"data":{"Catalog":{"searchStore":{"elements":[
            blocked, game("Orbit", "base"), game("Орбита", "base"), paid,
            mystery("2024-01-03T00:00:00Z", "next"), game("Orbit Deluxe", "extra"),
            mystery("2024-01-04T00:00:00Z", "later")
        ]}}}});
        let (games, upcoming) = load(
            &feed,
            region,
            || START,
            |url| {
                let name = url.rsplit('/').next().unwrap();
                assert!(matches!(name, "base" | "extra" | "next"));
                Some(PathBuf::from(name))
            },
            |_| panic!("unexpected Steam lookup"),
        );
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].title, "Orbit");
        assert_eq!(games[0].epic_items, ["ns:base"]);
        assert_eq!(games[0].image, Some(PathBuf::from("base")));
        assert_eq!(games[1].epic_items, ["ns:extra"]);
        assert_eq!(games[1].image, Some(PathBuf::from("extra")));
        assert_eq!(
            upcoming,
            Some((START + 172800, Some(PathBuf::from("next"))))
        );
    }

    #[test]
    fn both_images_can_load_during_steam_lookup_and_deadlines_are_rechecked() {
        use std::{cell::Cell, sync::mpsc, time::Duration};
        let feed = json!({"data":{"Catalog":{"searchStore":{"elements":[
            game("Orbit", "base"), mystery("2024-01-02T00:00:00Z", "reveal")
        ]}}}});
        let clock = Cell::new(START);
        let (tx, rx) = mpsc::channel::<mpsc::Sender<()>>();
        let timeout = Duration::from_secs(5);
        let (games, upcoming) = load(
            &feed,
            Region::test_market("ua"),
            || clock.get(),
            |_| {
                let (done, wait) = mpsc::channel();
                tx.send(done).unwrap();
                wait.recv_timeout(timeout).unwrap();
                None
            },
            |title| {
                assert_eq!(title, "Orbit");
                let one = rx.recv_timeout(timeout).unwrap();
                let two = rx.recv_timeout(timeout).unwrap();
                clock.set(START + 86400);
                one.send(()).unwrap();
                two.send(()).unwrap();
                0
            },
        );
        assert!(games.is_empty() && upcoming.is_none());
    }
}
