//! Rank the existing regional Epic feed locally. Epic's editorial order is
//! independent of the player's library and is not a personal recommendation.
use crate::{
    library::network::{epic_base_game, epic_genres, epic_items, epic_preorder, modules, EpicSale},
    model::{normalize, recommendation_key},
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Default)]
pub(crate) struct Seed {
    pub item: String,
    pub title: String,
    pub developer: String,
    pub weight: i32,
}

#[derive(Clone)]
pub(crate) struct Reason {
    pub item: String,
    pub text: String,
}

#[derive(Default)]
struct Card {
    developer: String,
    genres: Vec<u32>,
    ambiguous_studio: bool,
}

fn studio(name: &str) -> String {
    let name = normalize(name);
    match name.as_str() {
        "unknown" | "none" | "various" | "na" | "tba" | "неизвестно" => String::new(),
        _ => name,
    }
}

// Use only Epic's own genre fields. The display row can also contain Steam
// tags, and raw Epic tags may represent languages or launcher features.
fn catalog(data: &Value) -> HashMap<Vec<String>, Card> {
    let mut cards = HashMap::<_, Card>::new();
    for offer in modules(data)
        .into_iter()
        .flat_map(|m| m["offers"].as_array().into_iter().flatten())
        .map(|r| &r["offer"])
    {
        if offer["status"] != "ACTIVE"
            || !epic_base_game(offer)
            || epic_preorder(offer)
            || offer["isCodeRedemptionOnly"] == true
        {
            continue;
        }
        // A bundle can share its first catalog item with another edition.
        // Associate metadata with the whole sorted item set, never that
        // first item alone. Repeated modules often fill in different fields.
        let items = epic_items(offer);
        if items.is_empty() {
            continue;
        }
        let card = cards.entry(items).or_default();
        let developer = studio(offer["developerDisplayName"].as_str().unwrap_or_default());
        if !developer.is_empty() && !card.ambiguous_studio {
            if card.developer.is_empty() {
                card.developer = developer;
            } else if card.developer != developer {
                card.developer.clear();
                card.ambiguous_studio = true;
            }
        }
        card.genres.extend(
            epic_genres(offer)
                .into_iter()
                .filter(|&id| id < 1 << 31 && id != 4182),
        );
        card.genres.sort_unstable();
        card.genres.dedup();
    }
    cards
}

pub(crate) fn rank(data: &Value, seeds: &[Seed], rows: &mut [EpicSale]) -> HashMap<String, Reason> {
    let mut reasons = HashMap::new();
    if rows.is_empty() || seeds.is_empty() {
        return reasons;
    }
    let cards = catalog(data);
    let mut owned = HashSet::new();
    let mut titles = HashSet::new();
    let mut interests = Vec::new();
    let mut studios = HashMap::<String, &Seed>::new();
    for seed in seeds {
        if !seed
            .item
            .split_once(':')
            .is_some_and(|(ns, id)| !ns.is_empty() && !id.is_empty() && !id.contains(':'))
        {
            continue;
        }
        owned.insert(seed.item.as_str());
        let title = recommendation_key(&seed.title);
        if title.is_empty() {
            continue;
        }
        titles.insert(title);
        if seed.weight <= 0 {
            continue;
        }
        let card = cards.get(std::slice::from_ref(&seed.item));
        let mut developer = studio(&seed.developer);
        if developer.is_empty() {
            if let Some(card) = card {
                developer.clone_from(&card.developer);
            }
        }
        let genres = card.map_or(&[][..], |v| v.genres.as_slice());
        if !genres.is_empty() {
            interests.push((seed, developer, genres));
        } else if !developer.is_empty() {
            // Most owned titles are absent from this week's layout. Without
            // genres they can only match their own studio, at a fixed score.
            let strongest = studios.entry(developer).or_insert(seed);
            if seed.weight > strongest.weight {
                *strongest = seed;
            }
        }
    }
    if interests.is_empty() && studios.is_empty() {
        return reasons;
    }

    // Count each game once even when it's in several Epic modules. Common
    // genres are weak evidence, especially when they are the only match.
    let mut frequencies = HashMap::<u32, i32>::new();
    let mut count = 0;
    let card_for = |row: &EpicSale| cards.get(&row.epic_items);
    for card in rows.iter().filter_map(card_for) {
        count += 1;
        for &tag in &card.genres {
            *frequencies.entry(tag).or_default() += 1;
        }
    }
    for row in rows {
        let Some(card) = card_for(row) else { continue };
        let key = normalize(&row.offer.name);
        if key.is_empty()
            || titles.contains(&recommendation_key(&row.offer.name))
            || row.epic_items.iter().any(|id| owned.contains(id.as_str()))
        {
            continue;
        }
        // Keep the strongest explanation rather than summing repeated
        // licenses for the same game across different Epic accounts.
        let bonus_for =
            |similarity: i32, seed: &Seed| (similarity * (15 + seed.weight.min(30)) / 30).min(120);
        let mut best = studios
            .get(&card.developer)
            .map(|&seed| (bonus_for(48, seed), true, seed));
        for &(seed, ref developer, genres) in &interests {
            let same_studio = !developer.is_empty() && developer == &card.developer;
            let mut similarity = if same_studio { 48 } else { 0 };
            for tag in card.genres.iter().filter(|tag| genres.contains(tag)) {
                if matches!(*tag, 19 | 21 | 122 | 597) {
                    similarity += 7;
                } else {
                    similarity += 12 + 15 * count / (count + 5 * frequencies[tag]);
                }
            }
            if similarity < 12 {
                continue;
            }
            let bonus = bonus_for(similarity, seed);
            if best.is_none_or(|(score, _, _)| score < bonus) {
                best = Some((bonus, same_studio, seed));
            }
        }
        if let Some((bonus, same_studio, seed)) = best {
            let title = seed.title.trim();
            row.score = row.score.saturating_add(bonus);
            let prefix = if same_studio {
                "От авторов"
            } else {
                "Похоже на"
            };
            let mut short: String = title.chars().take(36).collect();
            if short.len() < title.len() {
                short.push_str("...");
            }
            reasons.insert(
                key,
                Reason {
                    item: seed.item.clone(),
                    text: format!("{prefix} {short}"),
                },
            );
        }
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::network::Offer;
    use serde_json::json;

    fn game(id: &str, developer: &str, tags: &[u32]) -> Value {
        let tags: Vec<_> = tags.iter().map(|id| json!({"id":id.to_string()})).collect();
        json!({"offer":{
            "status":"ACTIVE", "offerType":"BASE_GAME", "namespace":"ns",
            "items":[{"id":id}], "developerDisplayName":developer, "tags":tags
        }})
    }

    fn layout(offers: Vec<Value>) -> Value {
        json!({"data":{"Storefront":{"storefrontModulesPaginated":{"modules":[
            {"modules":[{"offers":offers}]}
        ]}}}})
    }

    fn sale(id: &str, name: &str) -> EpicSale {
        EpicSale {
            epic_items: vec![format!("ns:{id}")],
            offer: Offer {
                name: name.into(),
                tags: vec![1667, 1774],
                intro: String::new(),
                poster: None,
                epic: true,
                id: 0,
                cost: String::new(),
                sale: 0,
                cover: "",
            },
            slug: String::new(),
            steam: None,
            rank: 7,
            score: 3,
        }
    }

    fn wake() -> Seed {
        Seed {
            item: "ns:owned".into(),
            title: "Alan Wake 2".into(),
            weight: 20,
            ..Default::default()
        }
    }

    #[test]
    fn matching_catalog_licenses_add_one_bounded_bonus_and_preserve_rank() {
        let data = layout(vec![
            game("owned", "Remedy Entertainment", &[1218, 1336, 1210, 1370]),
            game(
                "remaster",
                "Remedy Entertainment",
                &[1216, 1218, 1210, 1370],
            ),
            game("horror", "Other", &[1218, 1370]),
            game("rpg", "Other", &[1216, 1367, 1370]),
        ]);
        let mut rows = vec![
            sale("owned", "Different localized title"),
            sale("remaster", "Alan Wake Remastered"),
            sale("horror", "Horror"),
            sale("rpg", "RPG"),
        ];
        let mut single = rows.clone();
        rank(&data, &[wake()], &mut single);
        let reasons = rank(&data, &[wake(), wake()], &mut rows);
        assert_eq!(reasons.len(), 2);
        assert_eq!(reasons["alanwakeremastered"].text, "От авторов Alan Wake 2");
        assert_eq!(reasons["horror"].text, "Похоже на Alan Wake 2");
        assert_eq!(rows[0].score, 3);
        assert_eq!(rows[3].score, 3);
        assert!(rows[1].score > rows[2].score && rows[2].score > 3);
        for (row, one) in rows.iter().zip(single) {
            assert_eq!(row.score, one.score);
            assert!(row.score <= 123);
            assert_eq!(row.rank, 7);
        }
    }

    #[test]
    fn repeated_epic_modules_fill_missing_fields_without_promoting_the_wrong_bundle() {
        let mut bundle = game("base", "Other Studio", &[1218]);
        bundle["offer"]["items"] = json!([{"id":"extra"}, {"id":"base"}]);
        let mut bundle_row = sale("base", "Another edition");
        bundle_row.epic_items.push("ns:extra".into());
        let history = Seed {
            developer: "Remedy".into(),
            ..wake()
        };
        let mut offers = vec![
            game("base", "", &[]),
            bundle,
            game("base", "Remedy", &[]),
            game("conflict", "Remedy", &[]),
            game("conflict", "Unverified studio", &[]),
            game("sequel", "Remedy", &[]),
            game("deluxe", "Remedy", &[]),
        ];
        let original = [
            sale("base", "New"),
            bundle_row,
            sale("conflict", "Conflicting metadata"),
            sale("sequel", "Alan Wake 3"),
            sale("deluxe", "Alan Wake 2 Deluxe Edition"),
        ];
        for _ in 0..2 {
            let mut rows = original.clone();
            let reasons = rank(
                &layout(offers.clone()),
                std::slice::from_ref(&history),
                &mut rows,
            );
            assert_eq!(reasons.len(), 2);
            assert!(reasons.contains_key("new") && reasons.contains_key("alanwake3"));
            for i in [1, 2, 4] {
                assert_eq!(rows[i].score, original[i].score);
            }
            offers.reverse();
        }
    }

    #[test]
    fn a_bundle_alone_cannot_lend_its_genres_to_a_base_license() {
        let mut bundle = game("owned", "Remedy", &[1218]);
        bundle["offer"]["items"] = json!([{"id":"owned"}, {"id":"soundtrack"}]);
        let common = game("candidate", "Elsewhere", &[1218]);
        let mut rows = [sale("candidate", "Candidate")];
        assert!(rank(&layout(vec![bundle, common.clone()]), &[wake()], &mut rows).is_empty());
        let enriched = layout(vec![
            game("owned", "", &[]),
            common,
            game("owned", "Remedy", &[1218]),
        ]);
        assert!(rank(&enriched, &[wake()], &mut rows).contains_key("candidate"));
    }

    #[test]
    fn licensed_studio_works_off_the_front_page_and_never_promotes_preorders() {
        let mut future = game("upcoming", "Remedy Entertainment", &[1218]);
        future["offer"]["prePurchase"] = json!(true);
        let data = layout(vec![game("one", "Remedy Entertainment", &[]), future]);
        let mut rows = [sale("one", "Control"), sale("upcoming", "Upcoming")];
        let seed = Seed {
            developer: "REMEDY Entertainment".into(),
            ..wake()
        };
        let reasons = rank(&data, &[seed], &mut rows);
        assert_eq!(reasons.len(), 1);
        assert!(reasons.contains_key("control"));
        assert_eq!(rows[1].score, 3);
    }

    #[test]
    fn studio_matches_use_the_strongest_seed_and_respect_untitled_licenses() {
        let data = layout(vec![
            game("new", "Remedy", &[]),
            game("owned", "Remedy", &[]),
        ]);
        let mut rows = [sale("new", "New"), sale("owned", "Localized game")];
        let seed = |id: &str, title: &str, weight| Seed {
            item: format!("ns:{id}"),
            title: title.into(),
            developer: "Remedy".into(),
            weight,
        };
        let seeds = [
            seed("one", "One", 2),
            seed("two", "Two", 25),
            seed("three", "Three", 12),
            seed("owned", "", 30),
        ];
        let reasons = rank(&data, &seeds, &mut rows);
        assert_eq!(reasons.len(), 1);
        assert_eq!(reasons["new"].item, "ns:two");
        assert_eq!((rows[0].score, rows[1].score), (67, 3));
    }

    #[test]
    fn checkout_ids_unknown_tags_and_other_namespaces_are_not_evidence() {
        let mut unrelated = game("other", "Studio", &[1218]);
        unrelated["offer"]["id"] = json!("owned");
        let data = layout(vec![
            unrelated,
            game("owned", "Unknown", &[1370, 9547, 19847]),
            game("next", "Unknown", &[1370, 9547, 19847, 1218]),
        ]);
        let mut rows = [sale("next", "Next")];
        let other = Seed {
            item: "wrong:other".into(),
            ..wake()
        };
        let ignored = Seed {
            developer: "Unknown".into(),
            weight: 0,
            ..wake()
        };
        assert!(rank(&data, &[wake(), other, ignored], &mut rows).is_empty());
        assert_eq!(rows[0].score, 3);
    }
}
