//! Public Workshop listings and descriptions require no account. Personal
//! subscriptions are supplied only by the authenticated Steam connection.
pub(crate) mod query;
use crate::{
    article_data::{self, Paragraph},
    guides::{attr, elements, line, picture, tag},
    native,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Sort {
    #[default]
    Popular,
    Recent,
}

impl Sort {
    fn key(self) -> &'static str {
        match self {
            Self::Popular => "trend",
            Self::Recent => "mostrecent",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Item {
    pub id: u64,
    pub title: String,
    pub author: String,
    pub image: Option<String>,
    pub summary: String,
    pub subscriptions: Option<u64>,
    pub stars: Option<u8>,
    pub votes: Option<u64>,
    pub views: Option<u64>,
    pub size: Option<u64>,
    pub updated: Option<u64>,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Batch {
    pub rows: Vec<Item>,
    pub more: bool,
}

const INVALID: &str = "Не удалось подтвердить, что материал относится к этой игре.";
const UNAVAILABLE: &str = "Мастерская Steam не ответила. Попробуйте позже.";
const RESTRICTED: &str = "Для просмотра этого материала Steam требует подтверждения возраста.";
const NO_TEXT: &str = "У материала нет доступного текстового описания.";
const LIMIT: usize = 4 * 1024 * 1024;

fn public_page(path: &str) -> Result<String, &'static str> {
    let bytes = native::fetch_progress("steamcommunity.com", path, false, Some(LIMIT + 1), |_| {})
        .ok_or_else(|| {
            if native::community_paused() {
                "Steam временно ограничил запросы. Проверьте Мастерскую через три минуты."
            } else {
                UNAVAILABLE
            }
        })?;
    if bytes.len() > LIMIT {
        return Err("Страница Мастерской слишком велика для просмотра в DASH.");
    }
    let html = String::from_utf8(bytes).map_err(|_| UNAVAILABLE)?;
    if html.contains("V_GetCookie( 'wants_mature_content_apps' )")
        || html.contains("id=\"agecheck_form\"")
    {
        return Err(RESTRICTED);
    }
    Ok(html)
}

#[cfg(any(test, feature = "previews"))]
pub fn list(app: u32, page: usize, sort: Sort) -> Result<Batch, &'static str> {
    search(app, page, sort, "")
}

pub fn search(app: u32, page: usize, sort: Sort, text: &str) -> Result<Batch, &'static str> {
    let path = search_path(app, page, sort, text)?;
    parse_listing(&public_page(&path)?, app, page as u32 + 1, sort, text)
}

fn search_path(app: u32, page: usize, sort: Sort, text: &str) -> Result<String, &'static str> {
    if app == 0 || text.chars().count() > query::LIMIT || text.chars().any(char::is_control) {
        return Err(INVALID);
    }
    let page = u32::try_from(page)
        .ok()
        .and_then(|n| n.checked_add(1))
        .ok_or(INVALID)?;
    let mut path = format!(
        "/workshop/browse/?appid={app}&browsesort={}&section=readytouseitems&p={page}&l=russian",
        sort.key()
    );
    if !text.is_empty() {
        path.push_str("&searchtext=");
        path.extend(url::form_urlencoded::byte_serialize(text.as_bytes()));
    }
    Ok(path)
}

pub fn read(app: u32, id: u64) -> Result<Vec<Paragraph>, &'static str> {
    if app == 0 || id == 0 {
        return Err(INVALID);
    }
    let path = format!("/sharedfiles/filedetails/?id={id}&l=russian");
    description(&public_page(&path)?, app, id)
}

// Deserialize just the public rendering payload. Ignore the rest of the
// page configuration and never execute script or follow links in the page.
#[derive(Deserialize)]
struct WorkshopPage {
    route: String,
    #[serde(rename = "renderContext")]
    context: RenderContext,
}

#[derive(Deserialize)]
struct RenderContext {
    #[serde(rename = "queryData")]
    queries: String,
}

fn embedded_data(html: &str) -> Option<WorkshopPage> {
    let raw = html.match_indices("<script ").find_map(|(i, _)| {
        let (open, tail) = html[i + 1..].split_once('>')?;
        if attr(open, "type")? != "application/json" || attr(open, "id")? != "valve-ssr-data" {
            return None;
        }
        Some(tail.split_once("</script>")?.0)
    })?;
    serde_json::from_str(raw).ok()
}

fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

#[cfg(test)]
fn listing(html: &str, app: u32, page: u32, sort: Sort) -> Result<Batch, &'static str> {
    parse_listing(html, app, page, sort, "")
}

fn parse_listing(
    html: &str,
    app: u32,
    page: u32,
    sort: Sort,
    text: &str,
) -> Result<Batch, &'static str> {
    let payload = embedded_data(html).ok_or(UNAVAILABLE)?;
    if payload.route != "/workshop/browse" {
        return Err(INVALID);
    }
    let body: Value = serde_json::from_str(&payload.context.queries).map_err(|_| UNAVAILABLE)?;
    let query = body["queries"]
        .as_array()
        .ok_or(UNAVAILABLE)?
        .iter()
        .find(|q| {
            let key = &q["queryKey"];
            let args = &key[1];
            key[0] == "workshop_browse"
                && number(&args["appid"]) == Some(app.into())
                && number(&args["page"]) == Some(page.into())
                && args["section"] == "readytouseitems"
                && args["browse_sort"] == sort.key()
                && args["search_text"].as_str().unwrap_or_default() == text
                && args["admin_view"] != true
        })
        .ok_or(INVALID)?;
    let state = &query["state"];
    let data = &state["data"];
    if state["status"] != "success" || data["eresult"] != 1 || data["current_page"] != page {
        return Err(UNAVAILABLE);
    }
    let pages = number(&data["total_pages"]).ok_or(UNAVAILABLE)?;
    if data.get("results").is_none() && data["total_count"] == 0 {
        return Ok(Batch::default());
    }
    let results = data["results"].as_array().ok_or(UNAVAILABLE)?;
    let mut names = HashMap::new();
    for creator in data["creator_player_link_details"]
        .as_array()
        .into_iter()
        .flatten()
        .take(100)
    {
        let public = &creator["public_data"];
        if public["content_country_restricted"] == true {
            continue;
        }
        if let (Some(id), Some(raw)) = (number(&public["steamid"]), public["persona_name"].as_str())
        {
            if let Some(name) = line(raw, 72) {
                names.insert(id, name);
            }
        }
    }
    let mut ids = HashSet::new();
    let rows: Vec<_> = results
        .iter()
        .take(100)
        .filter_map(|row| item(row, app, &names))
        .filter(|item| ids.insert(item.id))
        .collect();
    if rows.is_empty() && !results.is_empty() {
        return Err(UNAVAILABLE);
    }
    Ok(Batch {
        more: u64::from(page) < pages && !rows.is_empty(),
        rows,
    })
}

fn item(row: &Value, app: u32, authors: &HashMap<u64, String>) -> Option<Item> {
    if number(&row["consumer_appid"])? != u64::from(app) || row["banned"] != false {
        return None;
    }
    let id = number(&row["publishedfileid"]).filter(|&n| n > 0)?;
    let tags = row["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .take(12)
        .filter_map(|t| {
            line(
                t["display_name"].as_str().or_else(|| t["tag"].as_str())?,
                64,
            )
        })
        .collect();
    Some(Item {
        id,
        title: line(row["title"].as_str()?, 220)?,
        author: number(&row["creator"])
            .and_then(|id| authors.get(&id))
            .cloned()
            .unwrap_or_default(),
        image: row["preview_url"].as_str().and_then(picture),
        summary: row["short_description"]
            .as_str()
            .and_then(|s| line(s, 420))
            .unwrap_or_default(),
        subscriptions: number(&row["subscriptions"]),
        stars: number(&row["star_rating"])
            .filter(|s| (1..=5).contains(s))
            .map(|s| s as u8),
        votes: number(&row["total_votes"]),
        views: number(&row["views"]),
        size: number(&row["file_size"]).filter(|&n| n > 0),
        updated: number(&row["time_updated"]).filter(|&t| (1..=u32::MAX as u64).contains(&t)),
        tags,
    })
}

// Apply the same rendering limits and URL restrictions to untrusted UGC
// metadata that arrives from the account service instead of public HTML.
pub(crate) fn subscriptions(page: dash_cm::workshop::Page) -> Result<Batch, &'static str> {
    let mut seen = HashSet::new();
    let mut rows = Vec::with_capacity(page.rows.len());
    for r in page.rows {
        if r.id == 0 || !seen.insert(r.id) {
            return Err(INVALID);
        }
        let title = line(&r.title, 220)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("Работа №{}", r.id));
        rows.push(Item {
            id: r.id,
            title,
            image: r.image.as_deref().and_then(picture),
            summary: line(&r.summary, 420).unwrap_or_default(),
            subscriptions: r.subscriptions,
            views: r.views,
            size: r.size.filter(|&n| n > 0),
            updated: r.updated.filter(|&n| (1..=u32::MAX as u64).contains(&n)),
            tags: r.tags.iter().take(12).filter_map(|s| line(s, 64)).collect(),
            ..Default::default()
        });
    }
    Ok(Batch {
        rows,
        more: page.more,
    })
}

fn description(html: &str, app: u32, id: u64) -> Result<Vec<Paragraph>, &'static str> {
    let expected = format!("var publishedfileid = '{id}';");
    let file = html
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("var publishedfileid = "));
    let active = elements(html, "a", "apphub_sectionTab")
        .find(|(t, _)| {
            attr(t, "class").is_some_and(|s| s.split_ascii_whitespace().any(|c| c == "active"))
        })
        .and_then(|(t, _)| attr(t, "href"));
    let url = format!("https://steamcommunity.com/app/{app}/workshop/");
    if file != Some(expected.as_str()) || active != Some(url.as_str()) {
        return Err(INVALID);
    }

    let mut remaining = html;
    while let Some((_, open)) = tag(&mut remaining) {
        if attr(open, "id") != Some("sharedfiles_content_ctn") {
            continue;
        }
        if attr(open, "data-miniprofile-appid").and_then(|s| s.parse::<u32>().ok()) != Some(app) {
            return Err(INVALID);
        }
        let (_, text) = elements(remaining, "div", "workshopItemDescription")
            .find(|(t, _)| attr(t, "id") == Some("highlightContent"))
            .ok_or(NO_TEXT)?;
        if text.trim().is_empty() {
            return Err(NO_TEXT);
        }
        return article_data::paragraphs(text);
    }
    Err(INVALID)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const COVER: &str =
        "https://images.steamusercontent.com/ugc/9/0123456789ABCDEF0123456789ABCDEF01234567/";
    const DETAIL: &str = r#"<script>
        var publishedfileid = '501';
        </script>
        <a href="https://steamcommunity.com/app/730/workshop/" class="apphub_sectionTab active ">Мастерская</a>
        <div id="sharedfiles_content_ctn" data-miniprofile-appid="730">
          <div class="workshopItemDescription" id="highlightContent">
            <h2>Правила</h2><div>Играйте <b>вместе</b></div>
            <ul><li>Пункт</li></ul><script>hidden</script><img src="https://other.test/x.jpg">
          </div>
          <div>Комментарий вне описания</div>
        </div>"#;

    fn item_data() -> Value {
        json!({
            "publishedfileid":"501", "consumer_appid":730, "creator":"17", "banned":false,
            "title":"<b>Зимняя карта</b>", "short_description":"Снег &amp; лёд",
            "subscriptions":123, "star_rating":5, "total_votes":12, "file_size":"800",
            "views":500, "time_updated":1700000000, "tags":[{"display_name":"Карта"}],
            "preview_url":COVER
        })
    }

    fn page(rows: Vec<Value>) -> String {
        query_page(rows, "")
    }
    fn query_page(rows: Vec<Value>, keyword: &str) -> String {
        let data = json!({"queries":[
            {"queryKey":["unrelated"], "state":{"data":false}},
            {"queryKey":["workshop_browse", {"appid":730,"page":1,"section":"readytouseitems",
                "browse_sort":"trend","admin_view":false,"search_text":keyword},1],
             "state":{"status":"success","data":{"eresult":1,"current_page":1,"total_pages":2,
                "total_count":rows.len(),"results":rows,
                "creator_player_link_details":[{"public_data":{"steamid":"17","persona_name":"Автор"}}]
             }}}
        ]});
        let payload =
            json!({"route":"/workshop/browse","renderContext":{"queryData":data.to_string()}});
        format!(r#"<script type="application/json" id="valve-ssr-data" >{payload}</script>"#)
    }

    #[test]
    fn binds_public_search_to_the_exact_app_page_sort_and_text() {
        let q = "Карта A+B &appid=1";
        let path = search_path(730, 2, Sort::Recent, q).unwrap();
        let pairs = url::form_urlencoded::parse(path.split_once('?').unwrap().1.as_bytes())
            .collect::<HashMap<_, _>>();
        assert_eq!(pairs["appid"], "730");
        assert_eq!(pairs["p"], "3");
        assert_eq!(pairs["searchtext"], q);
        assert!(search_path(730, usize::MAX, Sort::Recent, "").is_err());
        let html = query_page(vec![item_data()], q);
        assert!(parse_listing(&html, 730, 1, Sort::Popular, q).is_ok());
        assert!(parse_listing(&html, 730, 1, Sort::Popular, "Карта").is_err());
        assert!(listing(&html, 730, 1, Sort::Popular).is_err());
    }

    #[test]
    fn subscriptions_keep_safe_images_and_skip_untrusted_markup() {
        use dash_cm::workshop::{Item as File, Page};
        let one = File {
            id: 55,
            creator: 0,
            title: "<b>Луна</b>".into(),
            image: Some(COVER.into()),
            summary: "<script>skip()</script>Лёд".into(),
            tags: vec!["<i>Карта</i>".into()],
            subscriptions: Some(7),
            views: None,
            size: Some(0),
            updated: None,
        };
        let second = File {
            id: 56,
            image: Some("https://example.org/ignored".into()),
            ..one.clone()
        };
        let batch = subscriptions(Page {
            rows: vec![one.clone(), second],
            more: true,
        })
        .unwrap();
        assert_eq!(batch.rows[0].title, "Луна");
        assert_eq!(batch.rows[0].image.as_deref(), Some(COVER));
        assert_eq!(batch.rows[0].summary, "Лёд");
        assert_eq!(batch.rows[0].tags, ["Карта"]);
        assert!(batch.more && batch.rows[1].image.is_none() && batch.rows[0].size.is_none());
        assert!(subscriptions(Page {
            rows: vec![one.clone(), one],
            more: false
        })
        .is_err());
    }

    #[test]
    fn cards_use_public_names_safe_thumbnails_and_real_counts() {
        let row = item_data();
        let data = page(vec![row.clone(), row]);
        let result = listing(&data, 730, 1, Sort::Popular).unwrap();
        assert_eq!(result.rows.len(), 1);
        assert!(result.more);
        let card = &result.rows[0];
        assert_eq!(card.id, 501);
        assert_eq!(card.title, "Зимняя карта");
        assert_eq!(card.summary, "Снег & лёд");
        assert_eq!(card.author, "Автор");
        assert_eq!(card.image.as_deref(), Some(COVER));
        assert_eq!(card.tags, ["Карта"]);
        assert_eq!(
            (card.views, card.votes, card.stars, card.subscriptions),
            (Some(500), Some(12), Some(5), Some(123))
        );
        assert_eq!((card.size, card.updated), (Some(800), Some(1700000000)));
        assert!(listing(&data, 440, 1, Sort::Popular).is_err());
        assert!(listing(&data, 730, 2, Sort::Popular).is_err());
        assert!(listing(&data, 730, 1, Sort::Recent).is_err());
    }

    #[test]
    fn omit_untrusted_metadata_and_skip_banned_or_cross_app_files() {
        let mut banned = item_data();
        banned["banned"] = json!(true);
        let mut unrelated = item_data();
        unrelated["consumer_appid"] = json!(4000);
        let mut row = item_data();
        row["creator"] = json!(55);
        row["preview_url"] =
            json!(COVER.replace("steamusercontent.com", "steamusercontent.com@other.test"));
        row["star_rating"] = json!(9);
        row["file_size"] = json!("-1");
        row["subscriptions"] = Value::Null;
        let result = listing(&page(vec![banned, unrelated, row]), 730, 1, Sort::Popular).unwrap();
        assert_eq!(result.rows.len(), 1);
        let card = &result.rows[0];
        assert!(card.author.is_empty() && card.image.is_none());
        assert!(card.stars.is_none() && card.size.is_none() && card.subscriptions.is_none());
        let empty = listing(&page(Vec::new()), 730, 1, Sort::Popular).unwrap();
        assert!(empty.rows.is_empty() && !empty.more);
        assert!(listing("unavailable", 730, 1, Sort::Popular).is_err());
        assert!(list(730, usize::MAX, Sort::Recent).is_err());
    }

    #[test]
    fn detail_is_bound_to_file_app_and_workshop() {
        let rows = description(DETAIL, 730, 501).unwrap();
        assert!(
            matches!(rows.as_slice(), [Paragraph::Heading(a),Paragraph::Text(b),Paragraph::Bullet(c)]
            if a=="Правила" && b=="Играйте вместе" && c=="Пункт")
        );
        assert!(description(DETAIL, 730, 502).is_err());
        assert!(description(DETAIL, 4000, 501).is_err());
        let other = DETAIL.replace("miniprofile-appid=\"730\"", "miniprofile-appid=\"440\"");
        assert!(description(&other, 730, 501).is_err());
        assert!(description(&DETAIL.replace("/workshop/", "/guides/"), 730, 501).is_err());
        assert!(read(730, 0).is_err());
    }

    #[test]
    #[ignore = "read-only public Steam Workshop listing and descriptions without sign-in"]
    fn live_workshop() {
        let aim = search(730, 0, Sort::Popular, "aim").expect("public workshop search");
        assert!(!aim.rows.is_empty() && aim.rows.iter().any(|r| r.image.is_some()));
        for (app, page, sort) in [
            (730, 0, Sort::Popular),
            (4000, 1, Sort::Recent),
            (294100, 0, Sort::Popular),
        ] {
            let cards = list(app, page, sort)
                .unwrap_or_else(|e| panic!("Workshop {app}, page {page}, {sort:?} - {e}"));
            assert!(cards.more && !cards.rows.is_empty(), "app {app}");
            assert!(
                cards.rows.iter().any(|r| r.image.is_some()
                    && !r.author.is_empty()
                    && r.subscriptions.is_some()),
                "public metadata for app {app}"
            );
            assert!(
                cards
                    .rows
                    .iter()
                    .take(3)
                    .any(|r| read(app, r.id).is_ok_and(|v| !v.is_empty())),
                "readable Workshop item for app {app}"
            );
        }
    }
}
