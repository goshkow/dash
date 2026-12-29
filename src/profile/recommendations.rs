//! Public reviews from a Steam Community profile. The listing already includes
//! each review's complete body. Expanding one does not contact the website.
use super::{
    community::{self, attr, elements, inner, tags},
    gallery::{fetch, MAX_PAGE},
    showcases, titles, visible_text,
};
use crate::discussions::plain;

const UNAVAILABLE: &str = "Не удалось загрузить обзоры Steam";
const HIDDEN: &str = "Обзоры недоступны для просмотра";
const LIMIT: usize = 32;

#[derive(Clone, Debug, Default)]
pub(crate) struct Item {
    pub app: u32,
    pub title: String,
    pub image: String,
    pub positive: Option<bool>,
    pub date: String,
    pub playtime: String,
    pub text: String,
    pub helpful: String,
    pub award: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Page {
    pub items: Vec<Item>,
    pub more: bool,
}

pub(crate) fn load(owner: u64, page: u32) -> Result<Page, &'static str> {
    if !dash_cm::is_person(owner) || !(1..=MAX_PAGE).contains(&page) {
        return Err(UNAVAILABLE);
    }
    // Resolve vanity names ourselves. Links in the response are never followed.
    let xml = fetch(&format!("/profiles/{owner}/?xml=1"), 384 * 1024)?;
    let subject = super::identity(owner, xml.as_bytes()).ok_or(UNAVAILABLE)?;
    if subject.private {
        return Err(HIDDEN);
    }
    let path = subject
        .path
        .as_deref()
        .and_then(|path| path.strip_suffix("/?l=russian"))
        .map_or_else(|| format!("/profiles/{owner}"), str::to_owned);
    let url = format!("{path}/recommended/?l=russian&p={page}");
    let mut list = listing(&fetch(&url, 2 * 1024 * 1024)?, &path, page)?;
    let names = titles::fetch(&list.items.iter().map(|i| i.app).collect::<Vec<_>>());
    for item in &mut list.items {
        if let Some(name) = names.get(&item.app) {
            item.title.clone_from(name);
        }
    }
    Ok(list)
}

fn awards(row: &str) -> String {
    let Some(block) = inner(row, "review_award_ctn") else {
        return String::new();
    };
    // The expand button repeats the grand total after the individual counts.
    let mut count = 0u32;
    for (tag, award) in elements(block, "review_award").take(64) {
        if attr(tag, "class")
            .split_ascii_whitespace()
            .any(|c| c == "more_btn")
        {
            continue;
        }
        if let Some(n) =
            inner(award, "review_award_count").and_then(|n| n.trim().parse::<u32>().ok())
        {
            count = count.saturating_add(n);
        }
    }
    if count > 0 {
        format!("Награды · {count}")
    } else {
        String::new()
    }
}

fn item(row: &str, profile: &str) -> Option<Item> {
    let body = inner(row, "review_box_content")?;
    let vote = inner(body, "vote_header")?;
    let title = inner(vote, "title")?;
    let link = tags(title).find(|tag| tag.starts_with("<a "))?;
    let id = attr(link, "href")
        .strip_prefix(profile)?
        .strip_prefix("/recommended/")?
        .trim_end_matches('/');
    let app = id
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == id)?;
    let (capsule, image) = elements(body, "game_capsule_ctn").next()?;
    if attr(capsule, "href").trim_end_matches('/')
        != format!("https://steamcommunity.com/app/{app}")
    {
        return None;
    }
    let image = elements(image, "game_capsule")
        .next()
        .and_then(|(img, _)| showcases::picture(img))
        .filter(|url| url.contains(&format!("/steam/apps/{app}/")))
        .unwrap_or_default();
    let positive = match visible_text(title, 64).as_str() {
        "Рекомендую" | "Recommended" => Some(true),
        "Не рекомендую" | "Not Recommended" => Some(false),
        _ => inner(vote, "thumb").and_then(|thumb| {
            tags(thumb).find_map(|tag| match attr(tag, "src").rsplit('/').next()? {
                "icon_thumbsUp.png" => Some(true),
                "icon_thumbsDown.png" => Some(false),
                _ => None,
            })
        }),
    };
    let helpful = inner(row, "header")
        .map(|s| visible_text(s, 120))
        .filter(|s| s.bytes().any(|b| b.is_ascii_digit()))
        .unwrap_or_default();
    let text = plain(inner(body, "content")?, 16_384, "\n");
    Some(Item {
        app,
        image,
        positive,
        text,
        helpful,
        title: String::new(),
        date: visible_text(inner(body, "posted").unwrap_or_default(), 100),
        playtime: visible_text(inner(vote, "hours").unwrap_or_default(), 100),
        award: awards(row),
    })
}

fn listing(html: &str, path: &str, page: u32) -> Result<Page, &'static str> {
    // The live Community template includes a stray quote here. Without this
    // targeted repair the HTML tokenizer reads the review grid as an attribute.
    let repaired;
    let html = if html.contains(r#"<div id="mainContents"">"#) {
        repaired = html.replacen(
            r#"<div id="mainContents"">"#,
            r#"<div id="mainContents">"#,
            1,
        );
        repaired.as_str()
    } else {
        html
    };
    if community::private(html) {
        return Err(HIDDEN);
    }
    let profile = format!("https://steamcommunity.com{path}");
    let heading = inner(html, "profile_small_header_text").ok_or(UNAVAILABLE)?;
    if !tags(heading).any(|tag| {
        matches!(
            attr(tag, "href")
                .trim_end_matches('/')
                .strip_prefix(&profile),
            Some("/reviews" | "/recommended")
        )
    }) {
        return Err(UNAVAILABLE);
    }
    let list = inner(html, "review_list").ok_or(UNAVAILABLE)?;
    let more = if let Some(pager) = inner(list, "workshopBrowsePagingControls") {
        if inner(pager, "page_current").and_then(|n| n.trim().parse().ok()) != Some(page) {
            return Err(UNAVAILABLE);
        }
        page < MAX_PAGE
            && elements(pager, "pagelink")
                .any(|(_, n)| n.trim().parse::<u32>().is_ok_and(|n| n > page))
    } else if page == 1 {
        false
    } else {
        return Err(UNAVAILABLE);
    };
    let mut items = Vec::new();
    for (_, row) in elements(list, "review_box").take(LIMIT) {
        if let Some(review) = item(row, &profile) {
            if !items.iter().any(|i: &Item| i.app == review.app) {
                items.push(review);
            }
        }
    }
    if items.is_empty()
        && (page != 1
            || more
            || list.contains("review_box")
            || inner(list, "review_stat")
                .and_then(|s| inner(s, "giantNumber"))
                .map(str::trim)
                != Some("0"))
    {
        return Err(UNAVAILABLE);
    }
    Ok(Page { items, more })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(body: &str) -> String {
        format!(
            r#"<div class="profile_small_header_text"><a href="https://steamcommunity.com/id/native/reviews/">Обзоры</a></div>
            <div id="mainContents""><div class="review_list"><div class="review_stat"><div class="giantNumber ellipsis">0</div></div>{body}</div></div>"#
        )
    }

    const ROW: &str = r#"<div class="review_box">
        <div class="header">1 пользователь посчитал этот обзор полезным</div>
        <div class="review_box_content">
        <a href="https://steamcommunity.com/app/42" class="game_capsule_ctn ">
        <img class="game_capsule"src="https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/42/capsule_184x69.jpg?t=7"></a>
        <div class="vote_header">
        <div class="title"><a href="https://steamcommunity.com/id/native/recommended/42/">Не рекомендую</a></div>
        <div class="hours">16.9 ч. всего</div></div>
        <div class="content ">Первая<br>Вторая &amp; третья</div>
        <div class="posted">Опубликовано 2 июня</div>
        <div class="review_award_ctn">
        <div class="review_award"><span class="review_award_count hidden">1</span></div>
        <div class="review_award"><span class="review_award_count">7</span></div>
        <div class="review_award more_btn tooltip"><span class="review_award_count">8</span></div>
        </div></div></div>"#;

    #[test]
    fn list_preserves_the_full_text_and_does_not_count_the_awards_twice() {
        let pager = r#"<div class="workshopBrowsePagingControls"><span class="page_current">1</span>
            <a class="pagelink" href="?p=2">2</a></div>"#;
        let full = "фраза ".repeat(1100);
        let doc = document(&format!("{pager}{ROW}{ROW}").replace("Первая", &full));
        let list = listing(&doc, "/id/native", 1).unwrap();
        assert!(list.more);
        assert_eq!(list.items.len(), 1);
        let r = &list.items[0];
        assert_eq!((r.app, r.positive), (42, Some(false)));
        assert!(r.image.ends_with("/capsule_184x69.jpg"));
        assert!(r.text.len() > 10_000 && r.text.ends_with("Вторая & третья"));
        assert_eq!(r.award, "Награды · 8");
        assert_eq!(r.playtime, "16.9 ч. всего");
        assert!(r.helpful.starts_with("1 ") && r.date.ends_with("2 июня"));
        assert!(listing(&doc, "/id/native", 2).is_err());
    }

    #[test]
    fn requires_public_matches_for_the_profile_game_and_review() {
        assert!(listing(&document(""), "/id/native", 1)
            .unwrap()
            .items
            .is_empty());
        assert!(listing(&document(ROW), "/id/other", 1).is_err());
        assert!(listing(
            &document(ROW).replace(">0<", ">7<").replace(ROW, ""),
            "/id/native",
            1
        )
        .is_err());
        let private = document(&format!(r#"<div class="profile_private_info"></div>{ROW}"#));
        assert_eq!(listing(&private, "/id/native", 1).unwrap_err(), HIDDEN);
        for bad in [
            ROW.replace("/id/native/", "/id/other/"),
            ROW.replace("/app/42", "/app/43"),
            ROW.replace("steamcommunity.com", "other.invalid"),
            ROW.replace("/recommended/42/", "/recommended/42/?r=1"),
        ] {
            assert!(listing(&document(&bad), "/id/native", 1).is_err());
        }
        let bad_image = ROW
            .replace("/apps/42/", "/apps/7/")
            .replace("Не рекомендую", "Recommended");
        let list = listing(&document(&bad_image), "/id/native", 1).unwrap();
        assert_eq!(list.items[0].positive, Some(true));
        assert!(list.items[0].image.is_empty());
    }

    #[test]
    #[ignore = "anonymous Steam Community profile with public reviews, DASH_REVIEWS_OWNER"]
    fn public_profile_reviews() {
        let id = std::env::var("DASH_REVIEWS_OWNER")
            .unwrap()
            .parse()
            .unwrap();
        let page = load(id, 1).unwrap();
        assert!((1..=LIMIT).contains(&page.items.len()));
        assert!(page.items.iter().any(|i| !i.title.is_empty()
            && !i.text.is_empty()
            && i.positive.is_some()
            && !i.date.is_empty()
            && !i.image.is_empty()));
        eprintln!(
            "{} public reviews, more {}, titles, text, votes and images verified",
            page.items.len(),
            page.more
        );
        if page.more {
            let next = load(id, 2).unwrap();
            assert!(
                !next.items.is_empty()
                    && next
                        .items
                        .iter()
                        .any(|i| !page.items.iter().any(|r| r.app == i.app))
            );
        }
    }
}
