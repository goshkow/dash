//! Read-only public Steam Community thread. Never infer posting permission
//! or a signed-in thread id from anonymous markup.
use crate::profile::{
    community::{attr, comment, elements, mini_id},
    gallery::fetch,
};
use dash_cm::profile_comments::{Comment, Page, PAGE_SIZE};
use serde_json::Value;

pub(super) fn load(subject: u64, start: u32) -> Option<Page> {
    if !dash_cm::is_person(subject) || start > i32::MAX as u32 - PAGE_SIZE {
        return None;
    }
    let path =
        format!("/comment/Profile/render/{subject}/-1/?start={start}&count={PAGE_SIZE}&l=russian");
    parse(&fetch(&path, 512 * 1024).ok()?, subject, start)
}

fn number(v: &Value) -> Option<u32> {
    // The render endpoint returns e.g. numeric start but a string pagesize.
    match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_u64()?.try_into().ok(),
        _ => None,
    }
}

fn parse(raw: &str, subject: u64, start: u32) -> Option<Page> {
    let data: Value = serde_json::from_str(raw).ok()?;
    let total = number(&data["total_count"])?;
    if data["success"] != true
        || data["name"].as_str()? != format!("Profile_{subject}")
        || number(&data["start"])? != start
        || number(&data["pagesize"])? != PAGE_SIZE
        || total > i32::MAX as u32
        || (start > 0 && start >= total)
    {
        return None;
    }
    let html = data["comments_html"].as_str()?;
    let mut comments = Vec::<Comment>::new();
    for (index, (tag, body)) in elements(html, "commentthread_comment").enumerate() {
        if index >= PAGE_SIZE as usize {
            return None;
        }
        let Some(row) = comment(tag, body) else {
            continue;
        };
        let id = attr(tag, "id")
            .strip_prefix("comment_")?
            .parse::<u64>()
            .ok()?;
        if matches!(id, 0 | u64::MAX) || comments.iter().any(|c| c.id == id) {
            return None;
        }
        let author = elements(body, "commentthread_author_link")
            .next()
            .and_then(|(link, _)| mini_id(link))
            .unwrap_or_default();
        let timestamp = elements(body, "commentthread_comment_timestamp")
            .find_map(|(tag, _)| attr(tag, "data-timestamp").parse().ok())
            .unwrap_or_default();
        comments.push(Comment {
            id,
            author,
            timestamp,
            name: row.name,
            text: row.text,
            avatar: row.image,
            ..Default::default()
        });
    }
    // Empty or malformed HTML must not replace a previously visible page.
    if comments.is_empty() != (total == 0) || comments.len() > (total - start) as usize {
        return None;
    }
    Some(Page {
        comments,
        total,
        start,
        can_post: false,
        thread: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const SUBJECT: u64 = 0x0110_0001_0000_0001;
    fn response() -> Value {
        let row = r#"<div class="commentthread_comment responsive_body_text  " id="comment_55" style="">
            <a class="hoverunderline commentthread_author_link" data-miniprofile="42"><bdi>Player</bdi></a>
            <div class="commentthread_comment_timestamp"></div>
            <div class="commentthread_comment_timestamp" data-timestamp="1761329127">Вчера</div>
            <div class="commentthread_comment_text">Nice!<br><img class="emoticon" alt=":heart:"></div></div>"#;
        let hidden = row
            .replace("responsive_body_text", "deleted")
            .replace("comment_55", "comment_56");
        serde_json::json!({"success":true,"name":format!("Profile_{SUBJECT}"),"start":6,
            "pagesize":"6", "total_count":20, "comments_html":format!("{hidden}{row}"),
            "can_post":true})
    }

    #[test]
    fn public_page_has_visible_authors_and_no_write_capability() {
        let p = parse(&response().to_string(), SUBJECT, 6).unwrap();
        assert_eq!((p.start, p.total, p.comments.len()), (6, 20, 1));
        assert!(!p.can_post && p.thread == 0);
        let c = &p.comments[0];
        assert_eq!(
            (c.id, c.author, c.timestamp),
            (55, 0x0110_0001_0000_002a, 1761329127)
        );
        assert_eq!(c.name, "Player");
        assert_eq!(c.text, "Nice!\n:heart:");
    }

    #[test]
    fn mismatched_private_or_broken_html_cannot_replace_the_thread() {
        let mut data = response();
        let raw = data.to_string();
        assert!(parse(&raw, SUBJECT + 1, 6).is_none());
        assert!(parse(&raw, SUBJECT, 0).is_none());
        data["success"] = false.into();
        assert!(parse(&data.to_string(), SUBJECT, 6).is_none());
        data["success"] = true.into();
        data["comments_html"] = "".into();
        assert!(parse(&data.to_string(), SUBJECT, 6).is_none());
        data["start"] = 0.into();
        data["total_count"] = 0.into();
        assert!(parse(&data.to_string(), SUBJECT, 0)
            .unwrap()
            .comments
            .is_empty());
    }

    #[test]
    #[ignore = "Reads a public profile without a Steam login"]
    fn public_profile_comments() {
        let id = std::env::var("DASH_COMMENTS_OWNER")
            .or_else(|_| std::env::var("DASH_REVIEWS_OWNER"))
            .unwrap()
            .parse()
            .unwrap();
        let page = load(id, 0).unwrap();
        assert!(!page.can_post && page.thread == 0);
        assert!(page
            .comments
            .iter()
            .any(|c| dash_cm::is_person(c.author) && c.timestamp > 0 && !c.text.is_empty()));
        eprintln!(
            "{} public comments in first window, {} total",
            page.comments.len(),
            page.total
        );
        if page.total > PAGE_SIZE {
            let next = load(id, PAGE_SIZE).unwrap();
            assert_eq!(next.start, PAGE_SIZE);
            assert!(!next.can_post && next.thread == 0);
            assert!(next
                .comments
                .iter()
                .any(|c| !page.comments.iter().any(|p| p.id == c.id)));
            let last = (next.total - 1) / PAGE_SIZE * PAGE_SIZE;
            if last > PAGE_SIZE {
                let end = load(id, last).unwrap();
                assert_eq!(end.start, last);
                assert!(!end.can_post && end.thread == 0 && !end.comments.is_empty());
                eprintln!("{} public comments at offset {last}", end.comments.len());
            }
        }
    }
}
