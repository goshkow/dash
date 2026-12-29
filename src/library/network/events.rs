//! Some games publish news through a franchise hub. Steam's storefront
//! explicitly lists the announcement IDs selected for this product.
use super::{age, image_cache, native, now, one_line, storefront_get, text, Story};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct Announcement {
    app: u32,
    gid: u64,
    time: u64,
    content: Arc<str>,
}

impl Announcement {
    fn link(&self) -> String {
        format!(
            "https://store.steampowered.com/news/app/{}/view/{}",
            self.app, self.gid
        )
    }

    pub(crate) fn body(&self, app: u32, story: &Story) -> Option<&str> {
        (app == self.app && story.timestamp == self.time && story.link == self.link())
            .then_some(self.content.as_ref())
    }
}

type Entry = (Story, Vec<String>);

impl Story {
    pub(crate) fn same_post(&self, other: &Self) -> bool {
        self.link == other.link || self.timestamp == other.timestamp && self.title == other.title
    }

    pub(crate) fn improves(&self, old: &Self) -> bool {
        self.timestamp > old.timestamp
            || self.timestamp == old.timestamp
                && self.same_post(old)
                && old.image.is_none()
                && self.image.is_some()
    }
}

fn clan_image(clan: u32, name: &str) -> Option<String> {
    let (hash, ext) = name.split_once('.')?;
    (clan != 0
        && matches!(ext, "jpg" | "png" | "webp" | "jpeg")
        && hash.len() == 40
        && hash.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| format!("https://clan.fastly.steamstatic.com/images/{clan}/{name}"))
}

fn inline_image(body: &str) -> Option<String> {
    body.split("{STEAM_CLAN_IMAGE}/").skip(1).find_map(|tail| {
        let (path, _) = tail.split_once("[/img]")?;
        let (clan, name) = path.split_once('/')?;
        clan_image(clan.parse().ok()?, name)
    })
}

fn covers(event: &Value, clan: u32, body: &str) -> Vec<String> {
    let mut urls = Vec::new();
    if let Ok(json) = serde_json::from_str::<Value>(text(&event["jsondata"])) {
        for field in ["localized_capsule_image", "localized_title_image"] {
            for index in [8, 0] {
                if let Some(url) = clan_image(clan, text(&json[field][index])) {
                    if !urls.contains(&url) {
                        urls.push(url);
                    }
                }
            }
        }
    }
    if let Some(url) = inline_image(body) {
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    urls
}

fn announcement(event: &Value, app: u32, now: u64) -> Option<Entry> {
    let post = &event["announcement_body"];
    let gid = text(&event["gid"]).parse::<u64>().ok()?;
    let clan = match &post["clanid"] {
        Value::String(s) if s.bytes().all(|c| c.is_ascii_digit()) => s.parse::<u32>().ok()?,
        n => u32::try_from(n.as_u64()?).ok()?,
    };
    let timestamp = post["posttime"].as_u64()?;
    let title = one_line(text(&post["headline"]));
    let body = post["body"].as_str()?.trim();
    if gid == 0
        || clan == 0
        || event["gid"] != post["event_gid"]
        || event["published"] != 1
        || event["hidden"] != 0
        || post["hidden"] != 0
        || post["banned"] != 0
        || timestamp == 0
        || timestamp > now
        || title.is_empty()
        || title.len() > 1024
        || body.is_empty()
        || body.len() > 256 * 1024
    {
        return None;
    }
    let item = Announcement {
        app,
        gid,
        time: timestamp,
        content: Arc::from(body),
    };
    Some((
        Story {
            timestamp,
            title,
            link: item.link(),
            date: age(timestamp),
            image: None,
            featured: Some(item),
        },
        covers(event, clan, body),
    ))
}

fn parse(html: &str, app: u32, time: u64) -> Option<Vec<Entry>> {
    let canonical = format!(r#"rel="canonical" href="https://store.steampowered.com/app/{app}/"#);
    let og = format!(r#"property="og:url" content="https://store.steampowered.com/app/{app}/"#);
    let head = html.split_once("</head>")?.0;
    if app == 0 || !(head.contains(&canonical) || head.contains(&og)) {
        return None;
    }
    let (_, tail) = html.split_once("var StoreDefaults")?;
    let data = tail.trim_start().strip_prefix('=')?.trim_start();
    let data = Value::deserialize(&mut serde_json::Deserializer::from_str(data)).ok()?;
    let rows = data["PartnerEventStore"].as_array()?;
    let ids = data["EventWebRowEmbed"]["announcementGIDList"].as_array()?;
    let mut list: Vec<Entry> = Vec::new();
    for id in ids.iter().take(6).filter_map(Value::as_str) {
        if !id.parse::<u64>().is_ok_and(|n| n > 0) {
            continue;
        }
        let Some((story, cover)) = rows
            .iter()
            .take(40)
            .find(|r| r["announcement_body"]["gid"] == id)
            .and_then(|row| announcement(row, app, time))
        else {
            continue;
        };
        if !list.iter().any(|(s, _)| s.link == story.link) {
            list.push((story, cover));
        }
    }
    Some(list)
}

fn featured(id: u32, country: &str) -> Option<Vec<Entry>> {
    if id == 0 || country.len() != 2 || !country.bytes().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    const LIMIT: usize = 2 * 1024 * 1024;
    let path = format!("/app/{id}/?cc={country}&l=russian");
    let bytes = native::fetch_progress(
        "store.steampowered.com",
        &path,
        false,
        Some(LIMIT + 1),
        |_| {},
    )?;
    if bytes.len() > LIMIT {
        return None;
    }
    parse(std::str::from_utf8(&bytes).ok()?, id, now())
}

fn events(data: &Value, id: u32, time: u64) -> Vec<Entry> {
    if data["success"] != 1 || id == 0 {
        return Vec::new();
    }
    data["events"]
        .as_array()
        .into_iter()
        .flatten()
        .take(3)
        // A franchise may return events for another app. Only the explicit
        // storefront selection in parse() can authorize those announcements.
        .filter(|event| event["appid"] == id)
        .filter_map(|event| announcement(event, id, time))
        .collect()
}

fn posts(feed: &Value, id: u32, time: u64) -> Vec<Entry> {
    feed["newsitems"]
        .as_array()
        .into_iter()
        .flatten()
        .take(3)
        .filter_map(|row| {
            let timestamp = row["date"].as_u64()?;
            let title = one_line(text(&row["title"]));
            if timestamp == 0 || timestamp > time || title.is_empty() || title.len() > 1024 {
                return None;
            }
            let story = Story {
                title,
                timestamp,
                date: age(timestamp),
                link: text(&row["url"]).trim().replacen("http://", "https://", 1),
                image: None,
                featured: None,
            };
            let body = crate::article_data::steam_body(feed, id, &story)?;
            let urls = inline_image(body).into_iter().collect();
            Some((story, urls))
        })
        .collect()
}

fn combine(rows: &mut Vec<Entry>, other: Vec<Entry>) {
    for (story, urls) in other {
        if let Some((existing, images)) = rows.iter_mut().find(|(s, _)| s.same_post(&story)) {
            if existing.featured.is_none() && story.featured.is_some() {
                *existing = story;
            }
            for url in urls {
                if !images.contains(&url) {
                    images.push(url);
                }
            }
        } else {
            rows.push((story, urls));
        }
    }
    rows.sort_by_key(|(s, _)| std::cmp::Reverse(s.timestamp));
}

fn entries(id: u32, country: Option<&str>) -> Vec<Entry> {
    let mut rows = Vec::new();
    if id == 0 {
        return rows;
    }
    // The full event has the article and localized artwork even when the
    // post starts with just a video and is absent from the store's short list.
    let path =
        format!("/events/ajaxgetpartnereventspageable/?appid={id}&offset=0&count=3&l=russian");
    if let Some(data) = storefront_get("store.steampowered.com", &path) {
        combine(&mut rows, events(&data, id, now()));
    }
    if rows.is_empty() {
        if let Some(data) = crate::article_data::steam_feed(id) {
            combine(&mut rows, posts(&data["appnews"], id, now()));
        }
    }
    if rows.is_empty() || rows.iter().take(2).any(|(_, urls)| urls.is_empty()) {
        if let Some(selected) = country.and_then(|cc| featured(id, cc)) {
            combine(&mut rows, selected);
        }
    }
    rows
}

pub(super) fn load(id: u32, country: Option<&str>) -> Vec<Story> {
    entries(id, country)
        .into_iter()
        .map(|(mut story, urls)| {
            story.image = urls.iter().find_map(|url| image_cache(url));
            story
        })
        .collect()
}

/// Publish the library tile immediately. Only its newest story needs artwork.
pub(crate) fn latest_news(id: u32, mut publish: impl FnMut(Story)) {
    if let Some((mut story, urls)) = entries(id, None).into_iter().next() {
        publish(story.clone());
        if let Some(path) = urls.iter().find_map(|url| image_cache(url)) {
            story.image = Some(path);
            publish(story);
        }
    }
}

pub(crate) fn game_news(id: u32, country: &str) -> Vec<Story> {
    load(id, Some(country))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn event_capsule_is_independent_of_inline_images_and_product_selection() {
        let name = "0244784446c68dfada0515cf61bee061c425b34c.png";
        let post = json!({"gid":"707790337158939152","event_gid":"707790337158939151",
            "clanid":39322709,"headline":"Introducing It Takes Another Two",
            "posttime":1796956855,"hidden":0,"banned":0,"body":"[previewyoutube=video][/previewyoutube][p]News[/p]"});
        let event = json!({"appid":1426210,"gid":"707790337158939151","published":1,"hidden":0,
            "announcement_body":post, "jsondata":json!({"localized_capsule_image":[name],
                "localized_title_image":["../bad.jpg"]}).to_string()});
        let mut page = json!({"success":1,"events":[event]});
        let (article, images) = events(&page, 1426210, 1796956855).pop().unwrap();
        assert_eq!(
            images,
            vec![format!(
                "https://clan.fastly.steamstatic.com/images/39322709/{name}"
            )]
        );
        assert!(crate::article_data::read(1426210, &article).is_ok());
        assert!(events(&page, 1426210, 1796956854).is_empty());
        assert!(events(&page, 730, 1796956855).is_empty());
        page["events"][0]["announcement_body"]["hidden"] = json!(1);
        assert!(events(&page, 1426210, 1796956855).is_empty());

        let mut tile = article.clone();
        tile.image = Some("event.png".into());
        assert!(tile.improves(&article));
        assert!(!article.improves(&tile));
        tile.timestamp -= 1;
        assert!(!tile.improves(&article));
    }

    #[test]
    fn full_post_can_supply_late_artwork_without_aliasing_repeated_titles() {
        let name = "a".repeat(40);
        let text = format!(
            "{}[img]{{STEAM_CLAN_IMAGE}}/42/{name}.jpg[/img]",
            "x".repeat(500)
        );
        let mut feed = json!({"appid":730,"newsitems":[{"appid":730,"title":"Patch",
            "date":100,"url":"https://steamstore-a.akamaihd.net/news/externalpost/steam_community_announcements/123",
            "gid":"123","feedname":"steam_community_announcements","contents":text}]});
        let mut items = posts(&feed, 730, 100);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].1,
            vec![format!(
                "https://clan.fastly.steamstatic.com/images/42/{name}.jpg"
            )]
        );
        assert!(inline_image("[img]{STEAM_CLAN_IMAGE}/42/../../photo.jpg[/img]").is_none());
        feed["newsitems"][0]["gid"] = json!("99");
        assert!(posts(&feed, 730, 100).is_empty());
        let mut earlier = items[0].0.clone();
        earlier.timestamp -= 1;
        earlier.link = "https://store.steampowered.com/news/app/730/view/999".into();
        combine(&mut items, vec![(earlier, vec![])]);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].0.timestamp, 100);
    }

    #[test]
    fn empty_news_does_not_replace_a_usable_cached_document() {
        let store = "store.steampowered.com";
        let path = "/events/ajaxgetpartnereventspageable/?appid=1426210";
        let cacheable = super::super::cacheable_document;
        assert!(!cacheable(store, path, &json!({"success":0,"events":[{}]})));
        assert!(!cacheable(store, path, &json!({"success":1,"events":[]})));
        assert!(!cacheable(
            "api.steampowered.com",
            "/ISteamNews/GetNewsForApp/v2/?appid=730",
            &json!({"appnews":{"newsitems":[]}})
        ));
        let epic = "store-content.ak.epicgames.com";
        assert!(!cacheable(epic, "/api/ru/content/blog", &json!([])));
        assert!(cacheable(
            epic,
            "/api/ru/content/blog",
            &json!([{"slug":"news"}])
        ));
    }

    #[test]
    fn only_announcements_selected_for_this_game_can_open() {
        let post = json!({"gid":"27","event_gid":"26","clanid":"42501705",
            "headline":"Новости издателя","posttime":100,"hidden":0,"banned":0,"body":"[b]Текст[/b]"});
        let event = json!({"appid":1938090,"gid":"26","published":1,"hidden":0,
            "announcement_body":post, "jsondata":r#"{"localized_capsule_image":["../bad.jpg"]}"#});
        let page = |event: Value| {
            format!(
                r#"<link rel="canonical" href="https://store.steampowered.com/app/4435490/test/"></head><script>var StoreDefaults = {}; never_run()</script>"#,
                json!({"PartnerEventStore":[event],"EventWebRowEmbed":{"announcementGIDList":["27","27"]}})
            )
        };
        let html = page(event.clone());
        assert!(parse(&html, 443549, 100).is_none());
        assert!(parse(&html, 4435490, 99).unwrap().is_empty());
        let mut numeric = event.clone();
        numeric["announcement_body"]["clanid"] = json!(42501705);
        assert_eq!(parse(&page(numeric), 4435490, 100).unwrap().len(), 1);
        let mut rows = parse(&html, 4435490, 100).unwrap();
        assert_eq!(rows.len(), 1);
        let (mut story, img) = rows.pop().unwrap();
        assert!(img.is_empty());
        assert!(crate::article_data::read(4435490, &story).is_ok());
        assert!(crate::article_data::read(1938090, &story).is_err());
        story.timestamp += 1;
        assert!(crate::article_data::read(4435490, &story).is_err());
        for (field, value) in [
            ("gid", json!("28")),
            ("event_gid", json!("25")),
            ("hidden", json!(1)),
            ("banned", json!(1)),
        ] {
            let mut changed = event.clone();
            changed["announcement_body"][field] = value;
            assert!(parse(&page(changed), 4435490, 100).unwrap().is_empty());
        }
    }

    #[test]
    #[ignore = "read-only public Steam events and their cached artwork"]
    fn live_it_takes_two_artwork() {
        let posts = game_news(1426210, "ua");
        let item = posts.iter().find(|s| s.timestamp == 1796956855).unwrap();
        let file = item.image.as_ref().expect("event artwork");
        let image = image::load_from_memory(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!((image.width(), image.height()), (800, 450));
        assert!(crate::article_data::read(1426210, item).is_ok());
    }

    #[test]
    #[ignore = "read-only public Steam storefront and event artwork"]
    fn live_featured_news() {
        let posts = game_news(4435490, "ua");
        assert!(!posts.is_empty());
        assert!(posts.iter().any(|s| s.image.is_some()));
        assert!(posts
            .iter()
            .any(|s| crate::article_data::read(4435490, s).is_ok()));
    }
}
