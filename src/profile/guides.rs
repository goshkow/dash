//! Public guides listed under a Steam profile's own workshop files. The
//! reader rechecks the app and publication on the individual guide page.
use super::{
    community::{self, attr, elements, inner, tags},
    gallery::{fetch, game_names, MAX_PAGE},
    showcases,
};
use crate::guides as reader;
use std::collections::HashMap;

const UNAVAILABLE: &str = "Не удалось загрузить руководства Steam";
const HIDDEN: &str = "Руководства недоступны для просмотра";
const LIMIT: usize = 32;

#[derive(Clone, Debug, Default)]
pub(crate) struct Item {
    pub id: u64,
    pub app: u32,
    pub title: String,
    pub image: String,
    pub game: String,
    pub summary: String,
    pub stars: Option<u8>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Page {
    pub items: Vec<Item>,
    pub more: bool,
}

fn route(owner: u64, xml: &str) -> Result<String, &'static str> {
    let subject = super::identity(owner, xml.as_bytes()).ok_or(UNAVAILABLE)?;
    if subject.private {
        return Err(HIDDEN);
    }
    let path = subject
        .path
        .as_deref()
        .and_then(|path| path.strip_suffix("/?l=russian"))
        .map_or_else(|| format!("/profiles/{owner}"), str::to_owned);
    Ok(format!("{path}/myworkshopfiles/"))
}

pub(crate) fn load(owner: u64, page: u32) -> Result<Page, &'static str> {
    if !dash_cm::is_person(owner) || !(1..=MAX_PAGE).contains(&page) {
        return Err(UNAVAILABLE);
    }
    // /guides/ redirects. Resolve the owner's canonical route without
    // following redirects or using an href from the response as a request.
    let xml = fetch(&format!("/profiles/{owner}/?xml=1"), 384 * 1024)?;
    let path = route(owner, &xml)?;
    let url = format!("{path}?section=guides&l=russian&p={page}");
    listing(&fetch(&url, 2 * 1024 * 1024)?, &path, page)
}

fn has(tag: &str, name: &str) -> bool {
    attr(tag, "class")
        .split_ascii_whitespace()
        .any(|c| c == name)
}

fn stars(body: &str) -> Option<u8> {
    let (tag, _) = elements(body, "fileRating").next()?;
    let src = attr(tag, "src").split('?').next()?;
    let (host, file) = src
        .strip_prefix("https://")?
        .split_once("/public/images/sharedfiles/")?;
    if !matches!(
        host,
        "community.akamai.steamstatic.com"
            | "community.fastly.steamstatic.com"
            | "community.cloudflare.steamstatic.com"
            | "community.steamstatic.com"
    ) {
        return None;
    }
    let value = file.strip_suffix("-star.png")?;
    if value.len() != 1 {
        return None;
    }
    value.parse().ok().filter(|n| (1..=5).contains(n))
}

fn card(container: &str, body: &str, names: &HashMap<u32, String>) -> Option<Item> {
    let mut links = elements(body, "workshopItemCollection");
    let (link, content) = links.next()?;
    let id = attr(link, "data-publishedfileid").parse::<u64>().ok()?;
    let app = attr(link, "data-appid").parse::<u32>().ok()?;
    let (outer, nonce) = attr(container, "id")
        .strip_prefix("sharedfile_")?
        .split_once('_')?;
    if id == 0
        || reader::hidden(container)
        || reader::hidden(link)
        || app == 0
        || links.next().is_some()
        || !link.starts_with("<a ")
        || outer != id.to_string()
        || nonce.is_empty()
        || !nonce.bytes().all(|c| c.is_ascii_digit())
        || attr(link, "data-publishedfileid") != outer
        || attr(link, "data-appid") != app.to_string()
        || attr(link, "href")
            != format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}")
        || !attr(link, "class").split_ascii_whitespace().all(|c| {
            matches!(
                c,
                "workshopItemCollection" | "ugc" | "ugc_show_warning_image"
            )
        })
        || !elements(content, "workshopItemApp").any(|(t, _)| has(t, "guide"))
    {
        return None;
    }
    // The title of the game is provided by the page's app filter, not by
    // the guide author. Never treat a free-form guide title as a game name.
    let game = names.get(&app)?.clone();
    let image = elements(content, "workshopItemPreviewImage")
        .filter(|(img, _)| !reader::hidden(img))
        .next()
        .and_then(|(img, _)| showcases::picture(img))
        .filter(|s| s.starts_with("https://images.steamusercontent.com/ugc/"))
        .unwrap_or_default();
    Some(Item {
        id,
        app,
        game,
        image,
        title: reader::line(inner(content, "workshopItemTitle")?, 220)?,
        summary: inner(content, "workshopItemShortDesc")
            .and_then(|text| reader::line(text, 420))
            .unwrap_or_default(),
        stars: stars(content),
    })
}

fn listing(html: &str, path: &str, page: u32) -> Result<Page, &'static str> {
    if community::private(html) || html.contains("id=\"agecheck_form\"") {
        return Err(HIDDEN);
    }
    let home = format!("https://steamcommunity.com{path}");
    let heading = inner(html, "HeaderUserInfoSection").ok_or(UNAVAILABLE)?;
    let mut active = elements(html, "sectionTab").filter(|(tag, _)| has(tag, "active"));
    let (tab, _) = active.next().ok_or(UNAVAILABLE)?;
    if !tags(heading).any(|tag| tag.starts_with("<a ") && attr(tag, "href") == home)
        || active.next().is_some()
        || !has(tab, "guides")
        || attr(tab, "href") != format!("{home}?section=guides")
        || !elements(html, "browseOption").any(|(t, _)| has(t, "selected") && has(t, "myfiles"))
    {
        return Err(UNAVAILABLE);
    }
    let (_, block) = elements(html, "clearfix")
        .find(|(t, _)| attr(t, "id") == "profileBlock")
        .ok_or(UNAVAILABLE)?;
    let mut cards = elements(block, "workshopItemCollectionContainer").peekable();
    if elements(block, "inventory_msg_ctn").any(|(t, _)| attr(t, "id") == "no_items") {
        return if page == 1 && cards.peek().is_none() {
            Ok(Page::default())
        } else {
            Err(UNAVAILABLE)
        };
    }
    let pager = inner(block, "workshopBrowsePagingControls").ok_or(UNAVAILABLE)?;
    let current = inner(pager, "page_current").map_or("1", str::trim);
    if current.parse().ok() != Some(page) {
        return Err(UNAVAILABLE);
    }
    let more = page < MAX_PAGE
        && elements(pager, "pagelink")
            .any(|(_, text)| text.trim().parse::<u32>().is_ok_and(|n| n > page));
    let names = game_names(html);
    let mut items = Vec::new();
    for (tag, body) in cards.take(LIMIT) {
        if let Some(item) = card(tag, body, &names) {
            if !items.iter().any(|i: &Item| i.id == item.id) {
                items.push(item);
            }
        }
    }
    if items.is_empty() {
        return Err(UNAVAILABLE);
    }
    Ok(Page { items, more })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u64 = 76561197960265739;
    const PATH: &str = "/id/sample/myworkshopfiles/";
    const CARD: &str = r#"<div id="sharedfile_81_732" class="workshopItemCollectionContainer">
        <a class="workshopItemCollection ugc_show_warning_image ugc" href="https://steamcommunity.com/sharedfiles/filedetails/?id=81" data-appid="42" data-publishedfileid="81">
        <div class="workshopItem"><img class="workshopItemPreviewImage" src="https://images.steamusercontent.com/ugc/9/0123456789ABCDEF0123456789ABCDEF01234567/?imw=200&amp;imh=200"></div>
        <div class="workshopItemDetails">
        <img class="fileRating" src="https://community.akamai.steamstatic.com/public/images/sharedfiles/4-star.png?v=2">
        <div class="workshopItemApp guide"></div>
        <div class="workshopItemTitle">Карта &amp; маршруты</div>
        <div class="workshopItemShortDesc">Начало [spoiler]тайна[/spoiler]</div>
        </div></a></div>"#;

    fn document(content: &str, pager: &str) -> String {
        format!(
            r#"<span class="HeaderUserInfoSection"><a href="https://steamcommunity.com{PATH}">Список</a></span>
        <div class="option ellipsis" id="sharedfiles_filterselect_app_option_1" onclick="javascript:SelectSharedFilesContentFilter({{ 'appid': '42' }});">Игра</div>
        <a href="https://steamcommunity.com{PATH}?section=guides" class="sectionTab  active guides">Руководства</a>
        <div class="browseOption selected myfiles"></div>
        <div id="profileBlock" class="clearfix"><div id="leftContents">
        <div class="workshopBrowsePagingControls">{pager}</div>
        {content}</div></div>"#
        )
    }

    #[test]
    fn vanity_and_numeric_routes_require_the_requested_public_account() {
        let xml = format!("<profile><steamID64>{OWNER}</steamID64><customURL>sample</customURL><privacyState>public</privacyState></profile>");
        assert_eq!(route(OWNER, &xml).unwrap(), PATH);
        assert_eq!(
            route(OWNER, &xml.replace("sample", "../other")).unwrap(),
            format!("/profiles/{OWNER}/myworkshopfiles/")
        );
        assert_eq!(
            route(OWNER, &xml.replace("public", "private")).unwrap_err(),
            HIDDEN
        );
        assert!(route(OWNER + 1, &xml).is_err());
        assert!(load(0, 1).is_err());
        assert!(load(OWNER, 0).is_err());
        assert!(load(OWNER, MAX_PAGE + 1).is_err());
    }

    #[test]
    fn profile_guide_pages_match_the_active_tab_current_page_and_rating() {
        let pager = r#"<span class="page_current">1</span><a class="pagelink">2</a>"#;
        let html = document(&CARD.repeat(2), pager);
        let result = listing(&html, PATH, 1).unwrap();
        assert!(result.more);
        assert_eq!(result.items.len(), 1);
        let item = &result.items[0];
        assert_eq!((item.id, item.app, item.stars), (81, 42, Some(4)));
        assert_eq!(item.title, "Карта & маршруты");
        assert_eq!(item.game, "Игра");
        assert_eq!(item.summary, "Начало [спойлер]");
        assert!(item.image.ends_with("?imw=200&imh=200"));
        assert!(listing(&html, PATH, 2).is_err());
        let end = document(CARD, r#"<span class="page_current">2</span>"#);
        assert!(!listing(&end, PATH, 2).unwrap().more);
        let empty = document(
            r#"<div class="view_inventory_page inventory_msg_ctn" id="no_items"></div>"#,
            "",
        );
        assert!(listing(&empty, PATH, 1).unwrap().items.is_empty());
        assert!(listing(&empty, PATH, 2).is_err());
        let unrated = document(CARD, "")
            .replace("4-star", "not-yet")
            .replace("images.steamusercontent.com", "example.invalid");
        let result = listing(&unrated, PATH, 1).unwrap();
        assert!(result.items[0].image.is_empty() && result.items[0].stars.is_none());
    }

    #[test]
    fn unrelated_profiles_files_and_unavailable_cards_do_not_open() {
        let html = document(CARD, "");
        for bad in [
            html.replacen("/id/sample/", "/id/other/", 1),
            html.replace("section=guides", "section=collections"),
            html.replace("selected myfiles", "selected myfavorites"),
            html.replace("workshopItemApp guide", "workshopItemApp mod"),
            html.replace("ugc_show_warning_image", "has_adult_content"),
            html.replace(
                "workshopItemCollectionContainer",
                "workshopItemCollectionContainer hidden",
            ),
            html.replace("data-appid=", "hidden data-appid="),
            html.replace("sharedfile_81_", "sharedfile_82_"),
            html.replace("filedetails/?id=81", "filedetails/?id=82"),
            html.replace("data-appid=\"42\"", "data-appid=\"41\""),
            html.replace("data-publishedfileid=\"81\"", "data-publishedfileid=\"82\""),
            document(&format!("<script>{CARD}</script>"), ""),
            document(
                &format!("<div class='inventory_msg_ctn' id='no_items'></div>{CARD}"),
                "",
            ),
            document("", ""),
        ] {
            assert!(listing(&bad, PATH, 1).is_err());
        }
        let private = format!("<div class='profile_private'></div>{html}");
        assert_eq!(listing(&private, PATH, 1).unwrap_err(), HIDDEN);
    }

    #[test]
    #[ignore = "anonymous public Steam guides and a readable entry, DASH_GUIDES_OWNER"]
    fn public_profile_guides() {
        let owner = std::env::var("DASH_GUIDES_OWNER").unwrap().parse().unwrap();
        let page = load(owner, 1).unwrap();
        assert!((1..=LIMIT).contains(&page.items.len()));
        assert!(page
            .items
            .iter()
            .any(|i| !i.image.is_empty() && !i.game.is_empty()));
        let (mut readable, mut images) = (0, 0);
        for item in page.items.iter().take(3) {
            let Ok(rows) = reader::read(item.app, item.id) else {
                continue;
            };
            readable += 1;
            for row in rows {
                if let crate::article_data::Paragraph::Illustration { url, .. } = row {
                    assert!(reader::picture(&url).as_deref() == Some(url.as_str()));
                    assert!(showcases::media_source(&url).is_some());
                    images += 1;
                }
            }
        }
        assert!(readable > 0);
        // The author can replace all illustrated guides with text-only ones.
        // Strict image counts belong to the stable parser fixtures.
        eprintln!("{readable} readable entries, {images} validated image references");
        if let Ok(value) = std::env::var("DASH_GUIDES_MIN_IMAGES") {
            assert!(
                images >= value.parse::<usize>().unwrap(),
                "Expected an illustrated public guide"
            );
        }
        if page.more {
            let next = load(owner, 2).unwrap();
            assert!(!next.items.is_empty());
            assert_ne!(page.items[0].id, next.items[0].id);
        }
        eprintln!(
            "{} public guides, more {}, text verified",
            page.items.len(),
            page.more
        );
    }
}
