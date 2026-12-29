//! Public profile media. Steam's grid uses separate, often tiny thumbnails.
//! Resolve the original from the selected publication only, never by guessing
//! a CDN path from the thumbnail or following a link in user-supplied text.
use super::{
    community::{self, attr, elements, inner, tags},
    showcases,
};
use crate::{article_data::decoded, discussions::plain, native};
use std::collections::{HashMap, HashSet};

pub(crate) const MAX_PAGE: u32 = 10_000;
pub(crate) const PAGE_SIZE: usize = 50;
const UNAVAILABLE: &str = "Не удалось загрузить публикации Steam";
const HIDDEN: &str = "Публикации недоступны для просмотра";
const HOST: &str = "steamcommunity.com";
const UGC: &str = "https://images.steamusercontent.com/ugc/";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Kind {
    Screenshots,
    Artwork,
}

impl Kind {
    fn route(self) -> &'static str {
        match self {
            Self::Screenshots => "screenshots",
            Self::Artwork => "images",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Item {
    pub id: u64,
    pub title: String,
    pub thumbnail: String,
    pub image: String,
    pub app: Option<u32>,
    pub game: String,
    pub date: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Page {
    pub items: Vec<Item>,
    pub more: bool,
}

pub(super) fn fetch(path: &str, limit: usize) -> Result<String, &'static str> {
    native::fetch_progress(HOST, path, false, Some(limit + 1), |_| {})
        .filter(|data| data.len() <= limit)
        .and_then(|data| String::from_utf8(data).ok())
        .ok_or_else(|| {
            if native::community_paused() {
                "Steam временно ограничил запросы. Попробуйте через три минуты"
            } else {
                UNAVAILABLE
            }
        })
}

// WinHTTP does not follow redirects. Resolve the same validated public
// vanity route as the profile, without taking any host or link from HTML.
fn base(owner: u64, kind: Kind, xml: &str) -> Result<String, &'static str> {
    let subject = super::identity(owner, xml.as_bytes()).ok_or(UNAVAILABLE)?;
    if subject.private {
        return Err(HIDDEN);
    }
    let profile = subject
        .path
        .as_deref()
        .and_then(|s| s.strip_suffix("/?l=russian"))
        .map_or_else(|| format!("/profiles/{owner}"), str::to_owned);
    Ok(format!("{profile}/{}", kind.route()))
}

pub(crate) fn load(owner: u64, kind: Kind, page: u32) -> Result<Page, &'static str> {
    if !dash_cm::is_person(owner) || !(1..=MAX_PAGE).contains(&page) {
        return Err(UNAVAILABLE);
    }
    let xml = fetch(&format!("/profiles/{owner}/?xml=1"), 384 * 1024)?;
    let route = base(owner, kind, &xml)?;
    load_listing(&route, page, |path| fetch(path, 2 * 1024 * 1024))
}

fn load_listing(
    route: &str,
    page: u32,
    mut get: impl FnMut(&str) -> Result<String, &'static str>,
) -> Result<Page, &'static str> {
    let path =
        format!("{route}?p={page}&sort=newestfirst&browsefilter=myfiles&view=grid&privacy=30");
    let result = listing(&get(&path)?, route, page)?;
    // Steam sometimes returns NoItemsContainer for a nonempty public album.
    // Confirm only that case, keeping the same owner, view and visibility.
    if page == 1 && result.items.is_empty() {
        return listing(&get(&format!("{path}&l=english"))?, route, page);
    }
    Ok(result)
}

pub(super) fn game_names(html: &str) -> HashMap<u32, String> {
    elements(html, "option")
        .take(2048)
        .filter_map(|(tag, contents)| {
            attr(tag, "id").strip_prefix("sharedfiles_filterselect_app_option_")?;
            let value = attr(tag, "onclick").split_once("'appid':")?.1.trim_start();
            let id = value.strip_prefix('\'')?.split_once('\'')?.0.parse().ok()?;
            Some((id, plain(contents, 96, " ")))
        })
        .collect()
}

fn item(tag: &str, body: &str, names: &HashMap<u32, String>) -> Option<Item> {
    let id = attr(tag, "data-publishedfileid").parse::<u64>().ok()?;
    if id == 0
        || attr(tag, "href") != format!("https://{HOST}/sharedfiles/filedetails/?id={id}")
        || !attr(tag, "class").split_ascii_whitespace().all(|c| {
            matches!(
                c,
                "profile_media_item" | "modalContentLink" | "auto_height" | "ugc"
            )
        })
    {
        return None;
    }
    let (wall, _) = elements(body, "imgWallItem").next()?;
    if attr(wall, "id") != format!("imgWallItem_{id}")
        || attr(wall, "class").trim() != "imgWallItem"
    {
        return None;
    }
    let css = attr(wall, "style")
        .trim()
        .strip_prefix("background-image:")?
        .trim();
    let thumbnail = decoded(
        css.trim_end_matches(';')
            .trim()
            .strip_prefix("url('")?
            .strip_suffix("')")?,
    );
    thumbnail.strip_prefix(UGC)?;
    showcases::media_source(&thumbnail)?;
    let app = attr(tag, "data-appid")
        .parse::<u32>()
        .ok()
        .filter(|n| !matches!(*n, 0 | 767));
    Some(Item {
        id,
        thumbnail,
        title: plain(
            inner(body, "imgWallHoverDescription").unwrap_or_default(),
            180,
            " ",
        ),
        app,
        game: app
            .and_then(|id| names.get(&id))
            .cloned()
            .unwrap_or_default(),
        ..Default::default()
    })
}

fn date_label(raw: &str) -> String {
    let label = plain(raw, 48, " ");
    let day = |s: &str| {
        chrono::NaiveDate::parse_from_str(s.trim(), "%a, %b %d %Y")
            .map(|d| d.format("%d.%m.%Y").to_string())
    };
    // Sparse galleries group a whole interval into a single row.
    if let Some((a, b)) = label.split_once(" - ") {
        if let (Ok(start), Ok(end)) = (day(a), day(b)) {
            return format!("{start} – {end}");
        }
    }
    day(&label).unwrap_or(label)
}

fn listing(html: &str, route: &str, page: u32) -> Result<Page, &'static str> {
    if community::private(html) {
        return Err(HIDDEN);
    }
    let href = format!("https://{HOST}{route}/");
    let heading = inner(html, "HeaderUserInfoSection").ok_or(UNAVAILABLE)?;
    if !tags(heading)
        .any(|tag| attr(tag, "href").trim_end_matches('/') == href.trim_end_matches('/'))
        || !html.contains("browsefilter: \"myfiles\"")
        || !html.contains("view: \"grid\"")
    {
        return Err(UNAVAILABLE);
    }
    if tags(html).any(|t| attr(t, "id") == "NoItemsContainer") {
        return if page == 1 {
            Ok(Page::default())
        } else {
            Err(UNAVAILABLE)
        };
    }
    let links = inner(html, "pagingPageLinks").ok_or(UNAVAILABLE)?;
    let current = inner(links, "pagingCurrentPage").map_or("1", str::trim);
    if current.parse().ok() != Some(page) {
        return Err(UNAVAILABLE);
    }
    let more = page < MAX_PAGE
        && elements(links, "pagingPageLink")
            .any(|(_, text)| text.trim().parse::<u32>().is_ok_and(|n| n > page));
    let names = game_names(html);
    let mut ids = HashSet::new();
    let mut items = Vec::new();
    // Both iterators yield slices of the same HTML. A date heading applies
    // to the following rows until Steam emits the next heading.
    let mut dates = elements(html, "image_grid_title").peekable();
    let mut date = String::new();
    for (tag, body) in elements(html, "profile_media_item").take(PAGE_SIZE) {
        while let Some((_, value)) = dates.next_if(|(start, _)| start.as_ptr() < tag.as_ptr()) {
            date = date_label(value);
        }
        if let Some(mut row) = item(tag, body, &names).filter(|row| ids.insert(row.id)) {
            row.date.clone_from(&date);
            items.push(row);
        }
    }
    if items.is_empty() {
        return Err(UNAVAILABLE);
    }
    Ok(Page { items, more })
}

pub(crate) fn detail(owner: u64, kind: Kind, id: u64) -> Result<String, &'static str> {
    if id == 0 || !dash_cm::is_person(owner) {
        return Err(UNAVAILABLE);
    }
    let path = format!("/sharedfiles/filedetails/?id={id}&l=russian");
    original(&fetch(&path, 2 * 1024 * 1024)?, owner, kind, id).ok_or(HIDDEN)
}

fn original(html: &str, owner: u64, kind: Kind, id: u64) -> Option<String> {
    if community::private(html) || !html.contains(&format!("var publishedfileid = '{id}';")) {
        return None;
    }
    if elements(html, "bannedNotification").any(|(t, _)| {
        !matches!(
            attr(t, "style").trim().trim_end_matches(';'),
            "display: none" | "display:none"
        )
    }) {
        return None;
    }
    let (author, _) = elements(inner(html, "creatorsBlock")?, "friendBlock").next()?;
    if attr(author, "data-miniprofile").parse().ok() != Some(owner as u32) {
        return None;
    }
    let expected = match kind {
        Kind::Screenshots => "screenshotEnlargeable",
        Kind::Artwork => "artPreviewImage",
    };
    let media = inner(html, "actualmediactn")?;
    let photo = tags(media)
        .find(|tag| attr(tag, "id") == "ActualMedia" && attr(tag, "class").trim() == expected)?;
    let url = attr(photo, "src").split('?').next()?;
    url.strip_prefix(UGC)?;
    showcases::media_source(url)?;
    Some(url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u64 = 76561197960265739;
    const ROUTE: &str = "/id/sample/screenshots";
    const IMAGE: &str =
        "https://images.steamusercontent.com/ugc/4321/0123456789ABCDEF0123456789ABCDEF01234567/";

    fn card(id: u64) -> String {
        format!(
            r#"<a class="profile_media_item modalContentLink ugc"
          href="https://steamcommunity.com/sharedfiles/filedetails/?id={id}" data-appid="400" data-publishedfileid="{id}">
          <div class="imgWallItem  " id="imgWallItem_{id}" style="background-image: url('{IMAGE}?imw=320&amp;ima=fit');">
            <div class="imgWallHoverDescription"><q>Part &amp; parcel</q></div>
          </div></a>"#
        )
    }

    fn grid(contents: &str) -> String {
        format!(
            r#"<script>var query = {{browsefilter: "myfiles", view: "grid"}}</script>
        <span class="HeaderUserInfoSection"><a href="https://steamcommunity.com{ROUTE}/">Screenshots</a></span>
        <div class="option" id="sharedfiles_filterselect_app_option_12"
          onclick="javascript:SelectSharedFilesContentFilter({{ 'appid': '400' }});">Portal</div>
        <div class="pagingPageLinks"><span class="pagingCurrentPage">1</span>
        <a class="pagingPageLink" href="?p=2">2</a></div>
        {contents}"#
        )
    }

    #[test]
    fn routes_check_identity_privacy_and_page_before_network() {
        let xml = format!("<profile><steamID64>{OWNER}</steamID64><customURL>sample</customURL><privacyState>public</privacyState></profile>");
        assert_eq!(base(OWNER, Kind::Screenshots, &xml).unwrap(), ROUTE);
        assert_eq!(
            base(OWNER, Kind::Artwork, &xml.replace("sample", "../../etc")).unwrap(),
            format!("/profiles/{OWNER}/images")
        );
        assert!(base(OWNER + 1, Kind::Screenshots, &xml).is_err());
        assert!(base(OWNER, Kind::Screenshots, &xml.replace("public", "private")).is_err());
        assert!(load(0, Kind::Artwork, 1).is_err());
        assert!(load(OWNER, Kind::Screenshots, MAX_PAGE + 1).is_err());
        assert!(load(OWNER, Kind::Artwork, 0).is_err());
        assert!(detail(OWNER, Kind::Artwork, 0).is_err());
    }

    #[test]
    fn grid_keeps_order_game_group_date_and_paging() {
        let html = grid(&format!(
            r#"<div class="image_grid_title"> Thu, Sep 04 2025 </div>
        {a}{a}{b}<div class="image_grid_title"> Mon, Sep 01 2025 </div>{c}"#,
            a = card(11),
            b = card(8),
            c = card(1)
        ));
        let page = listing(&html, ROUTE, 1).unwrap();
        assert!(page.more);
        assert_eq!(
            page.items.iter().map(|row| row.id).collect::<Vec<_>>(),
            [11, 8, 1]
        );
        let first = &page.items[0];
        assert_eq!(first.title, "Part & parcel");
        assert_eq!(first.game, "Portal");
        assert_eq!(first.app, Some(400));
        assert_eq!(first.thumbnail, format!("{IMAGE}?imw=320&ima=fit"));
        assert!(first.image.is_empty());
        assert_eq!(page.items[1].date, "04.09.2025");
        assert_eq!(page.items[2].date, "01.09.2025");
        assert_eq!(
            date_label("Thu, Jul 17 2025 - Mon, Aug 04 2025"),
            "17.07.2025 – 04.08.2025"
        );
        assert!(listing(&html, ROUTE, 2).is_err());
        assert!(listing(&html, "/id/other/screenshots", 1).is_err());
        assert!(listing(&html, "/id/sample/images", 1).is_err());
        let last = html.replace("pagingCurrentPage\">1", "pagingCurrentPage\">2");
        assert!(!listing(&last, ROUTE, 2).unwrap().more);
    }

    #[test]
    fn public_grid_excludes_hidden_mismatched_and_arbitrary_urls() {
        let good = card(19);
        for bad in [
            format!("<script>{good}</script>"),
            good.replace(
                "images.steamusercontent.com",
                "images.steamusercontent.com.other",
            ),
            good.replace("imw=320", "redirect=site"),
            good.replace("imgWallItem_19", "imgWallItem_1"),
            good.replace("id=19", "id=20"),
            good.replace("imgWallItem  ", "imgWallItem spoiler"),
            good.replace("modalContentLink", "modalContentLink hidden"),
            format!(r#"{good}<div class="profile_private_info"></div>"#),
        ] {
            assert!(listing(&grid(&bad), ROUTE, 1).is_err());
        }
        assert!(listing(&grid(&good).replace("myfiles", "myfavorites"), ROUTE, 1).is_err());
        let empty = grid(r#"<div id="NoItemsContainer"></div>"#);
        assert!(listing(&empty, ROUTE, 1).unwrap().items.is_empty());
        assert!(listing(&empty, ROUTE, 2).is_err());
        assert!(listing("<html></html>", ROUTE, 1).is_err());
    }

    #[test]
    fn confirm_empty_first_grid_once_without_retrying_private_or_populated_pages() {
        let empty = grid(r#"<div id="NoItemsContainer"></div>"#);
        let full = grid(&card(42));
        let hidden = grid(r#"<div class="profile_private_info"></div>"#);
        let mut paths = Vec::new();
        let recovered = load_listing(ROUTE, 1, |path| {
            paths.push(path.to_owned());
            Ok(if paths.len() == 1 {
                empty.clone()
            } else {
                full.clone()
            })
        })
        .unwrap();
        assert_eq!(recovered.items[0].id, 42);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[1], format!("{}&l=english", paths[0]));
        for (html, expected) in [(&full, 1), (&hidden, 1), (&empty, 2)] {
            let mut n = 0;
            let response = load_listing(ROUTE, 1, |_| {
                n += 1;
                Ok(html.clone())
            });
            assert_eq!(n, expected);
            if html == &hidden {
                assert!(matches!(response, Err(HIDDEN)));
            } else {
                assert_eq!(response.unwrap().items.is_empty(), html == &empty);
            }
        }
        let mut answers = [empty, hidden].into_iter();
        assert!(matches!(
            load_listing(ROUTE, 1, |_| Ok(answers.next().unwrap())),
            Err(HIDDEN)
        ));
    }

    #[test]
    fn enlarged_media_is_scoped_to_creator_kind_and_publication() {
        let html = format!(
            r#"<script>var publishedfileid = '81';</script>
        <div class="bannedNotification" style="display: none"></div>
        <div class="actualmediactn"><a href="https://example.invalid">
           <img id="ActualMedia" class="screenshotEnlargeable" src="{IMAGE}?imw=1024&amp;imh=640">
        </a></div>
        <div class="creatorsBlock"><div class="friendBlock persona offline" data-miniprofile="{}"></div></div>"#,
            OWNER as u32
        );
        let got = |html: &str| original(html, OWNER, Kind::Screenshots, 81);
        assert_eq!(got(&html).as_deref(), Some(IMAGE));
        assert!(got(&html.replace("display: none", "display: block")).is_none());
        assert!(got(&html.replace(IMAGE, "http://example.org/")).is_none());
        assert!(original(&html, OWNER + 1, Kind::Screenshots, 81).is_none());
        assert!(original(&html, OWNER, Kind::Screenshots, 18).is_none());
        assert!(original(&html, OWNER, Kind::Artwork, 81).is_none());
        let art = html.replace("screenshotEnlargeable", "artPreviewImage");
        assert_eq!(
            original(&art, OWNER, Kind::Artwork, 81).as_deref(),
            Some(IMAGE)
        );
    }

    #[test]
    #[ignore = "anonymous public Steam profile with screenshots and artwork, DASH_GALLERY_OWNER"]
    fn public_profile_gallery() {
        let owner = std::env::var("DASH_GALLERY_OWNER")
            .unwrap()
            .parse()
            .unwrap();
        for kind in [Kind::Screenshots, Kind::Artwork] {
            let page = load(owner, kind, 1).unwrap();
            let first = page
                .items
                .first()
                .unwrap_or_else(|| panic!("no public Steam media for {kind:?}"));
            let url = detail(owner, kind, first.id).unwrap();
            assert!(showcases::media_source(&url).is_some());
            assert!(page.items.len() <= PAGE_SIZE);
            eprintln!(
                "{kind:?} {} items, more {}, expanded original verified",
                page.items.len(),
                page.more
            );
        }
    }
}
