//! Read-only Steam Community forums. Neither links nor markup from a post are
//! used as request targets. Pages are fetched without cookies or a Steam key.
use crate::{
    article_data::{paragraphs, Paragraph},
    native,
};
use std::collections::HashSet;

const HOST: &str = "steamcommunity.com";
const WIRE_LIMIT: usize = 2 * 1024 * 1024;
const MAX_PAGE: usize = 99_999;
const INVALID: &str = "Недопустимый адрес обсуждения.";
const UNAVAILABLE: &str = "Не удалось получить обсуждения Steam. Попробуйте ещё раз.";
const RESTRICTED: &str =
    "Steam ограничил просмотр обсуждений этой игры без подтверждения настроек контента.";
const NOT_FOUND: &str = "Тема удалена, перенесена или недоступна для публичного просмотра.";

#[derive(Clone, Debug)]
pub struct Batch {
    pub rows: Vec<Topic>,
    pub more: bool,
}
#[derive(Clone, Debug)]
pub struct Topic {
    pub id: u64,
    pub forum: u64,
    pub title: String,
    pub author: String,
    pub replies: u32,
    pub date: String,
}
#[derive(Clone, Debug)]
pub struct Thread {
    pub posts: Vec<Post>,
    pub more: bool,
}
#[derive(Clone, Debug)]
pub struct Post {
    pub author: String,
    pub text: String,
    pub date: String,
}

fn fetch(path: &str) -> Result<String, &'static str> {
    let bytes = native::fetch_progress(HOST, path, false, Some(WIRE_LIMIT + 1), |_| {})
        .ok_or(UNAVAILABLE)?;
    if bytes.len() > WIRE_LIMIT {
        return Err(UNAVAILABLE);
    }
    let html = String::from_utf8(bytes).map_err(|_| UNAVAILABLE)?;
    if html.contains("class=\"contentcheck_header\"")
        || html.contains("class='contentcheck_header'")
    {
        return Err(RESTRICTED);
    }
    Ok(html)
}

pub fn list(app: u32, page: usize) -> Result<Batch, &'static str> {
    if app == 0 || page > MAX_PAGE {
        return Err(INVALID);
    }
    let body = fetch(&format!(
        "/app/{app}/discussions/?l=russian&fp={}",
        page + 1
    ))?;
    parse_list(&body, app, page)
}

pub fn read(app: u32, forum: u64, id: u64, page: usize) -> Result<Thread, &'static str> {
    if app == 0 || id == 0 || page > MAX_PAGE {
        return Err(INVALID);
    }
    let body = fetch(&format!(
        "/app/{app}/discussions/{forum}/{id}/?l=russian&ctp={}",
        page + 1
    ))?;
    parse_thread(&body, id, page)
}

// Steam returns HTML, not XML. Match complete class tokens and balanced
// elements so a quote or spoiler nested in a reply cannot cut it off early.
pub(crate) struct Tag<'a> {
    before: &'a str,
    name: &'a str,
    attrs: &'a str,
}
impl<'a> Tag<'a> {
    pub(crate) fn opening(&self) -> &'a str {
        &self.before[..self.name.len() + self.attrs.len() + 2]
    }

    pub(crate) fn attr(&self, key: &str) -> Option<&'a str> {
        let mut rest = self.attrs.trim_start();
        while !rest.is_empty() {
            let end = rest.find(|c: char| c.is_ascii_whitespace() || c == '=')?;
            if end == 0 {
                return None;
            }
            let name = &rest[..end];
            rest = rest[end..].trim_start();
            let Some(after) = rest.strip_prefix('=') else {
                continue;
            };
            rest = after.trim_start();
            let value = if let Some(mark @ ('"' | '\'')) = rest.chars().next() {
                let (value, after) = rest[1..].split_once(mark)?;
                rest = after.trim_start();
                value
            } else {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let value = &rest[..end];
                rest = rest[end..].trim_start();
                value
            };
            if name.eq_ignore_ascii_case(key) {
                return Some(value);
            }
        }
        None
    }
    fn has(&self, class: &str) -> bool {
        self.attr("class")
            .is_some_and(|classes| classes.split_ascii_whitespace().any(|c| c == class))
    }
}

pub(crate) fn next_tag<'a>(input: &mut &'a str) -> Option<Tag<'a>> {
    loop {
        let current = *input;
        let before = &current[current.find('<')?..];
        if before.starts_with("<!--") {
            *input = before.split_once("-->")?.1;
            continue;
        }
        let mut quote = 0;
        let end = before.bytes().position(|b| {
            if quote != 0 {
                if b == quote {
                    quote = 0
                }
            } else if matches!(b, b'\'' | b'"') {
                quote = b
            } else if b == b'>' {
                return true;
            }
            false
        })?;
        *input = &before[end + 1..];
        let inner = &before[1..end];
        let split = inner.find(char::is_whitespace).unwrap_or(inner.len());
        let (name, attrs) = inner.split_at(split);
        if matches!(name, "script" | "style") {
            let close = if name == "script" {
                "</script>"
            } else {
                "</style>"
            };
            *input = input.split_once(close)?.1;
            continue;
        }
        return Some(Tag {
            before,
            name,
            attrs,
        });
    }
}

pub(crate) fn elements<'a>(
    html: &'a str,
    class: &'a str,
) -> impl Iterator<Item = (Tag<'a>, &'a str)> {
    let mut rest = html;
    std::iter::from_fn(move || loop {
        let start = next_tag(&mut rest)?;
        if !matches!(start.name, "div" | "a" | "span" | "img") || !start.has(class) {
            continue;
        }
        if start.name == "img" {
            return Some((start, ""));
        }
        let body = rest;
        let mut depth = 1usize;
        loop {
            let tag = next_tag(&mut rest)?;
            if tag.name == start.name {
                depth += 1;
            } else if tag.name.strip_prefix('/') == Some(start.name) {
                depth -= 1;
                if depth == 0 {
                    return Some((start, &body[..body.len() - tag.before.len()]));
                }
            }
        }
    })
}

fn field<'a>(row: &'a str, class: &'static str) -> Option<&'a str> {
    elements(row, class).next().map(|(_, inner)| inner)
}
pub(crate) fn plain(raw: &str, limit: usize, separator: &str) -> String {
    if raw.len() > 128 * 1024 {
        return "Слишком длинное сообщение".into();
    }
    let Ok(lines) = paragraphs(raw) else {
        return String::new();
    };
    let mut text = lines
        .into_iter()
        .map(|line| match line {
            Paragraph::Text(t) | Paragraph::Heading(t) => t,
            Paragraph::Bullet(t) => format!("• {t}"),
            Paragraph::Illustration { .. } => String::new(),
        })
        .collect::<Vec<_>>()
        .join(separator);
    text.retain(|c| !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'));
    if let Some((pos, _)) = text.char_indices().nth(limit) {
        text.truncate(pos);
        text.push('…')
    }
    text
}
fn author(row: &str, class: &'static str) -> String {
    field(row, class)
        .map(|name| plain(name, 80, " "))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Игрок Steam".into())
}
fn date(row: &str, class: &'static str) -> String {
    let mut rest = row;
    while let Some(tag) = next_tag(&mut rest) {
        if tag.has(class) {
            if let Some(time) = tag
                .attr("data-timestamp")
                .and_then(|v| v.parse().ok())
                .and_then(|v| jiff::Timestamp::from_second(v).ok())
            {
                return time
                    .to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%d.%m.%Y %H:%M")
                    .to_string();
            }
        }
    }
    field(row, class)
        .map(|s| plain(s, 48, " "))
        .unwrap_or_default()
}
fn number(text: &str) -> Option<u32> {
    text.chars()
        .filter(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}
fn has_more(html: &str, page: usize) -> bool {
    if page >= MAX_PAGE {
        return false;
    }
    let mut rest = html;
    let mut end = None;
    while let Some(tag) = next_tag(&mut rest) {
        if tag.name != "span" {
            continue;
        }
        let Some(id) = tag.attr("id") else { continue };
        if !id.starts_with("forum_") && !id.starts_with("commentthread_") {
            continue;
        }
        let value = || rest.split_once('<').and_then(|(text, _)| number(text));
        if id.ends_with("_pageend") {
            end = value()
        }
        if id.ends_with("_pagetotal") {
            return matches!((end,value()),(Some(n),Some(count)) if n>0 && n<count);
        }
    }
    false
}

fn ids(link: &str, app: u32) -> Option<(u64, u64)> {
    let path = link
        .strip_prefix("https://steamcommunity.com")
        .unwrap_or(link);
    let path = path
        .split(['?', '#'])
        .next()?
        .strip_prefix(&format!("/app/{app}/discussions/"))?;
    let (forum, topic) = path.trim_end_matches('/').split_once('/')?;
    if !forum
        .bytes()
        .chain(topic.bytes())
        .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let id = topic.parse().ok()?;
    (id != 0).then_some((forum.parse().ok()?, id))
}

fn parse_list(html: &str, app: u32, page: usize) -> Result<Batch, &'static str> {
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for (_, row) in elements(html, "forum_topic").take(64) {
        let Some((forum, id)) =
            elements(row, "forum_topic_overlay").find_map(|(tag, _)| ids(tag.attr("href")?, app))
        else {
            continue;
        };
        let Some(name) = field(row, "forum_topic_name") else {
            continue;
        };
        let title = plain(name, 320, " ");
        if title.is_empty() || !seen.insert(id) {
            continue;
        }
        let replies = field(row, "forum_topic_reply_count")
            .and_then(|raw| number(&plain(raw, 32, " ")))
            .unwrap_or_default();
        rows.push(Topic {
            id,
            forum,
            title,
            replies,
            author: author(row, "forum_topic_op"),
            date: date(row, "forum_topic_lastpost"),
        });
    }
    if rows.is_empty() && !html.contains("forum_topics_container") {
        return Err(UNAVAILABLE);
    }
    Ok(Batch {
        more: !rows.is_empty() && has_more(html, page),
        rows,
    })
}
fn post(row: &str, raw: &str, author_class: &'static str) -> Post {
    let text = plain(raw, 12_000, "\n\n");
    Post {
        author: author(row, author_class),
        text: if text.is_empty() {
            "В сообщении нет доступного текста.".into()
        } else {
            text
        },
        date: date(row, "commentthread_comment_timestamp"),
    }
}
fn parse_thread(html: &str, id: u64, page: usize) -> Result<Thread, &'static str> {
    let op_id = format!("forum_op_{id}");
    let body_id = format!("forum_op_content_{id}");
    let (_, op) = elements(html, "forum_op")
        .find(|(t, _)| t.attr("id") == Some(op_id.as_str()))
        .ok_or(NOT_FOUND)?;
    let mut posts = Vec::new();
    if page == 0 {
        let (_, body) = elements(op, "content")
            .find(|(t, _)| t.attr("id") == Some(body_id.as_str()))
            .ok_or(NOT_FOUND)?;
        posts.push(post(op, body, "forum_op_author"));
    }
    let mut seen = HashSet::new();
    for (_, row) in elements(html, "commentthread_comment").take(64) {
        let Some((tag, body)) = elements(row, "commentthread_comment_text").next() else {
            continue;
        };
        if tag.attr("id").is_some_and(|key| !seen.insert(key)) {
            continue;
        }
        posts.push(post(row, body, "commentthread_author_link"));
    }
    Ok(Thread {
        more: !posts.is_empty() && has_more(html, page),
        posts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_app_and_numeric_topic_are_required() {
        assert_eq!(
            ids(
                "https://steamcommunity.com/app/730/discussions/0/563672718158982789/?l=russian",
                730
            ),
            Some((0, 563672718158982789))
        );
        assert_eq!(ids("/app/730/discussions/777/5/", 730), Some((777, 5)));
        for bad in [
            "https://steamcommunity.com.evil.example/app/730/discussions/0/5/",
            "https://steamcommunity.com@attacker.example/app/730/discussions/0/5/",
            "/app/620/discussions/0/5/",
            "/app/730/discussions/0/5/comments",
            "/app/730/discussions/0/0",
            "/app/730/discussions/../5",
            "/app/730/discussions/3/18446744073709551616",
        ] {
            assert!(ids(bad, 730).is_none());
        }
        assert_eq!(list(0, 0).unwrap_err(), INVALID);
        assert_eq!(list(730, usize::MAX).unwrap_err(), INVALID);
        assert_eq!(read(730, 0, 0, 0).unwrap_err(), INVALID);
    }

    #[test]
    fn topic_attributes_counts_and_pagination() {
        let item = r#"<div data-panel='{"example":"a > b"}' class="forum_topic unread">
              <a class="forum_topic_overlay" href="https://steamcommunity.com/app/730/discussions/0/76/"></a>
              <div class="forum_topic_details"><div class="forum_topic_reply_count"><img src="https://example.com/999.png">1,234</div>
              <div class="forum_topic_lastpost" data-timestamp="1767146685">recent</div></div>
              <div class="forum_topic_name "><b>Карта</b> &amp; тактика<script>bad()</script></div>
              <div class='forum_topic_op'>Player <a href="https://example.com">1</a></div>
            </div>"#;
        let html = format!(
            r#"<script>var dummy="{item}"</script><div class="forum_topics_container">{item}{item}</div>
                <span id="forum_General_123_pageend">15</span>
                <span id="forum_General_123_pagetotal">1,900</span>"#
        );
        let batch = parse_list(&html, 730, 0).unwrap();
        assert!(batch.more);
        assert_eq!(batch.rows.len(), 1);
        let row = &batch.rows[0];
        assert_eq!((row.id, row.forum, row.replies), (76, 0, 1234));
        assert_eq!(row.author, "Player 1");
        assert_eq!(row.title, "Карта & тактика");
        assert!(!row.date.is_empty() && row.date != "recent");
        assert!(!has_more(&html.replace("1,900", "15"), 0));
        assert!(parse_list("<html>login required</html>", 730, 0).is_err());
    }

    #[test]
    fn opening_post_once_nested_replies_and_removed_topics() {
        let op = r#"<div class='forum_op ' id='forum_op_76'>
            <a class='hoverunderline forum_op_author '>Анна<span></span></a>
            <div class='date commentthread_comment_timestamp' data-timestamp='1767146685'>date</div>
            <div class="content" id="forum_op_content_76">С чего начать?<br>Часть 2</div>
            </div>"#;
        let reply = r#"<div class='commentthread_comment responsive_body'>
            <a class='hoverunderline commentthread_author_link'><bdi>Alex<span></span></bdi></a>
            <div class='commentthread_comment_timestamp'>
            <div class='commentthread_comment_timestamp' data-timestamp='1767146785'>other</div></div>
            <div class='commentthread_comment_text' id='comment_content_89'>
            <div class='bb_quote'>Цитата</div>Ответ
            <iframe src='https://invalid.example'>hidden</iframe>
            <script>bad()</script>
            <a href='https://invalid.example'>совет</a></div>
            </div>"#;
        let page = format!("{op}{reply}{reply}");
        let result = parse_thread(&page, 76, 0).unwrap();
        assert_eq!(result.posts.len(), 2);
        assert!(!result.more);
        assert_eq!(result.posts[0].author, "Анна");
        assert_eq!(result.posts[0].text, "С чего начать?\n\nЧасть 2");
        let comment = &result.posts[1];
        assert_eq!(comment.author, "Alex");
        assert!(!comment.date.is_empty() && comment.date != "other");
        for expected in ["Цитата", "Ответ", "совет"] {
            assert!(comment.text.contains(expected))
        }
        for bad in ["hidden", "bad()", "https", "<"] {
            assert!(!comment.text.contains(bad))
        }
        assert_eq!(parse_thread(&page, 76, 1).unwrap().posts.len(), 1);
        assert_eq!(parse_thread(&page, 77, 0).unwrap_err(), NOT_FOUND);
        assert_eq!(plain("а\u{202e}бвг", 2, " "), "аб…");
    }

    #[test]
    #[ignore = "explicit public Steam discussion test, no cookies or sign-in"]
    fn public_discussions() {
        for app in [730, 620, 413150] {
            let batch = list(app, 0).expect("Public forum listing");
            let topic = batch
                .rows
                .iter()
                .find(|row| row.replies > 0)
                .expect("Topic with replies");
            let thread = read(app, topic.forum, topic.id, 0).expect("Open public topic");
            assert!(thread.posts.len() > 1);
            assert!(thread
                .posts
                .iter()
                .all(|p| !p.author.is_empty() && !p.text.is_empty()));
            assert!(thread.posts.iter().any(|p| !p.date.is_empty()));
            println!(
                "{app}: {} topics, {} posts",
                batch.rows.len(),
                thread.posts.len()
            );
        }
        match list(1091500, 0) {
            Ok(batch) => assert!(!batch.rows.is_empty()),
            Err(reason) => assert_eq!(reason, RESTRICTED),
        }
    }
}
