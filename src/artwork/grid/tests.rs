use super::*;
use serde_json::json;

#[test]
fn selected_game_wins_over_steam_and_other_stores_use_search() {
    assert_eq!(
        game_url(620, Some(99)).unwrap().path(),
        "/api/v2/games/id/99"
    );
    assert_eq!(
        game_url(620, None).unwrap().path(),
        "/api/v2/games/steam/620"
    );
    assert_eq!(game_url(0, None), Err(NOT_FOUND));
    assert_eq!(game_url(620, Some(0)), Err(NOT_FOUND));
    let url = search_url("  А/B ?x=1#test ").unwrap();
    assert_eq!(
        url.path(),
        "/api/v2/search/autocomplete/%D0%90%2FB%20%3Fx=1%23test"
    );
    assert!(url.query().is_none() && url.fragment().is_none());
    assert!(search_url("..").is_err());
    assert!(search_url(" \n").is_err());
}

#[test]
fn only_static_filtered_images_in_pages_of_six() {
    for (slot, kind) in [
        (Slot::Cover, "grids"),
        (Slot::Hero, "heroes"),
        (Slot::Logo, "logos"),
        (Slot::Icon, "icons"),
    ] {
        let url = images_url(slot, 12, 3).unwrap();
        assert_eq!(url.path(), format!("/api/v2/{kind}/game/12"));
        let options: std::collections::HashMap<_, _> = url.query_pairs().collect();
        for (field, value) in [
            ("types", "static"),
            ("nsfw", "false"),
            ("epilepsy", "false"),
            ("humor", "false"),
            ("limit", "6"),
            ("page", "3"),
        ] {
            assert_eq!(options[field], value);
        }
        assert_eq!(
            options.get("dimensions").map(|v| v.as_ref()),
            (slot == Slot::Cover).then_some("600x900")
        );
        assert_eq!(
            options.get("mimes").map(|v| v.as_ref()),
            (slot == Slot::Icon).then_some("image/png")
        );
    }
}

#[test]
fn rejects_remote_errors_and_invalid_game_metadata() {
    assert_eq!(
        parse_response(br#"{"success":false,"errors":["private detail"]}"#),
        Err(INVALID)
    );
    assert_eq!(parse_response(b"<html>"), Err(INVALID));
    let reply = parse_response(
        br#"{"success":true,"data":[{"id":7,"name":" Example "},{"id":0,"name":"bad"},{"id":1}]}"#,
    )
    .unwrap();
    let found: Vec<_> = reply["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(game_match)
        .collect();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, 7);
    assert_eq!(found[0].name, "Example");
}

#[test]
fn only_canonical_image_paths_on_the_approved_cdn() {
    for path in [
        "grid/a.png",
        "logo_thumb/b.webp",
        "file/sgdb-cdn/icon/abc/32/256x256.png",
    ] {
        assert!(cdn_url(&format!("{CDN}{path}")).is_ok());
    }
    for bad in [
        "http://cdn2.steamgriddb.com/grid/a.png",
        "https://cdn2.steamgriddb.com.evil.example/grid/a.png",
        "https://cdn2.steamgriddb.com@evil.example/grid/a.png",
        "https://cdn2.steamgriddb.com:444/grid/a.png",
        "https://www.steamgriddb.com/api/v2/grid/a.png",
        "https://cdn2.steamgriddb.com/grid/%2e%2e/a.png",
        "https://cdn2.steamgriddb.com/grid/../a.png",
        "https://cdn2.steamgriddb.com/grid/a.svg",
        "https://cdn2.steamgriddb.com/grid/a.jpg?x=b.png",
        "file:///C:/a.jpg",
    ] {
        assert_eq!(download(bad), Err(BAD_IMAGE));
    }
}

#[test]
fn pagination_uses_server_total_even_when_filtering_items() {
    let image = json!({
        "id": 10, "author": {"name": "Artist"}, "width": 600, "height": 900,
        "url": format!("{CDN}grid/image.png"), "thumb": format!("{CDN}thumb/image.jpg")
    });
    let mut reply = json!({"page": 0, "total": 12, "data": vec![image; 6]});
    reply["data"][0]["thumb"] = json!("https://example.org/a.jpg");
    reply["data"][1]["nsfw"] = json!(true);
    reply["data"][2]["tags"] = json!(["epilepsy"]);
    reply["data"][3]["animated"] = json!(true);
    let page = parse_page(&reply, "Test".into(), 0).unwrap();
    assert!(page.more);
    assert_eq!(page.title, "Test");
    assert_eq!(page.items.len(), 2);
    let first = &page.items[0];
    assert_eq!((first.id, first.width, first.height), (10, 600, 900));
    assert_eq!(first.author, "Artist");
    assert_ne!(first.thumb, first.url);
    assert!(parse_page(&reply, "Test".into(), 1).is_err());
    reply["page"] = json!(1);
    assert!(!parse_page(&reply, "Test".into(), 1).unwrap().more);
    assert!(parse_page(&reply, "Test".into(), usize::MAX).is_err());
}

#[test]
fn streaming_budget_applies_even_without_a_content_length() {
    let mut bytes = vec![];
    append(&mut bytes, b"ab", 3).unwrap();
    append(&mut bytes, b"c", 3).unwrap();
    assert!(append(&mut bytes, b"d", 3).is_err());
    assert_eq!(bytes, b"abc");
}

#[test]
fn invalid_or_unverified_key_never_connects_in_tests() {
    assert_eq!(connect("invalid\r\nHeader: bad"), Err(BAD_KEY));
    assert_eq!(connect("  "), Err(BAD_KEY));
    assert_eq!(connect("synthetic-value"), Err(NETWORK));
    assert!(!configured());
    assert!(matches!(search("Test"), Err(MISSING)));
    assert!(matches!(list(Slot::Hero, 620, None, 0), Err(MISSING)));
    assert_eq!(disconnect(), Ok(()));
}
