//! Public library news. A story URL identifies a post, never an HTTP destination.
use crate::{
    library::network::{self, Story},
    native,
};
use serde_json::Value;

#[derive(Clone, Debug)]
pub enum Paragraph {
    Heading(String),
    Text(String),
    Bullet(String),
    Illustration { url: String, thumb: bool },
}

const INVALID: &str = "Не удалось подтвердить источник этой публикации.";
const UNAVAILABLE: &str = "Не удалось загрузить статью. Попробуйте ещё раз.";
const NO_TEXT: &str = "В публикации нет текста для чтения в DASH. Проверьте источник.";
const TOO_LARGE: &str = "Статья слишком велика для просмотра в DASH.";
const EPIC: &str = "store-content.ak.epicgames.com";
const WIRE_LIMIT: usize = 2 * 1024 * 1024;
const MAX_ROWS: usize = 160;
const MAX_CHARS: usize = 50_000;
const ROW_CHARS: usize = 1600;

enum Source<'a> {
    SteamPost(u64),
    SteamEvent,
    Epic(&'a str),
}

fn positive_id(value: &str) -> Option<u64> {
    let n: u64 = value.parse().ok()?;
    (n > 0 && value == n.to_string()).then_some(n)
}

fn source(app: u32, link: &str) -> Option<Source<'_>> {
    if app == 0 {
        let slug = link.strip_prefix("https://store.epicgames.com/ru/news/")?;
        return ((1..=240).contains(&slug.len())
            && slug.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
        .then_some(Source::Epic(slug));
    }
    for host in ["steamstore-a.akamaihd.net", "store.steampowered.com"] {
        let prefix = format!("https://{host}/news/externalpost/steam_community_announcements/");
        if let Some(id) = link.strip_prefix(&prefix) {
            return Some(Source::SteamPost(positive_id(id)?));
        }
    }
    for prefix in [
        format!("https://store.steampowered.com/news/app/{app}/view/"),
        format!("https://steamcommunity.com/ogg/{app}/announcements/detail/"),
        format!("https://steamcommunity.com/games/{app}/announcements/detail/"),
    ] {
        if let Some(id) = link.strip_prefix(&prefix) {
            positive_id(id)?;
            return Some(Source::SteamEvent);
        }
    }
    None
}

/// Only for an explicit click on the original source.
pub fn official_url(app: u32, story: &Story) -> Option<String> {
    source(app, &story.link).map(|_| story.link.clone())
}

fn public_json(host: &str, path: &str) -> Result<Value, &'static str> {
    let bytes = native::fetch_progress(host, path, false, Some(WIRE_LIMIT + 1), |_| {})
        .ok_or(UNAVAILABLE)?;
    if bytes.len() > WIRE_LIMIT {
        return Err(TOO_LARGE);
    }
    serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)
}

pub(crate) fn steam_feed(app: u32) -> Option<Value> {
    let path = format!("/ISteamNews/GetNewsForApp/v2/?appid={app}&count=3&maxlength=0&feeds=steam_community_announcements&l=russian");
    network::storefront_get("api.steampowered.com", &path)
}

pub fn read(app: u32, story: &Story) -> Result<Vec<Paragraph>, &'static str> {
    if !(1..u32::MAX as u64).contains(&story.timestamp) {
        return Err(INVALID);
    }
    match source(app, &story.link).ok_or(INVALID)? {
        Source::Epic(slug) => {
            // The same Epic feed used by network::epic_news includes full articles.
            if let Some(feed) = network::storefront_get(EPIC, "/api/ru/content/blog") {
                if let Some(body) = feed
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(100)
                    .find_map(|row| epic_body(row, slug, story))
                {
                    return paragraphs(body);
                }
            }
            // An older post may no longer be present in the current feed.
            let row = public_json(EPIC, &format!("/api/ru/content/blog/{slug}"))?;
            paragraphs(epic_body(&row, slug, story).ok_or(INVALID)?)
        }
        Source::SteamEvent if story.featured.is_some() => {
            let item = story.featured.as_ref().ok_or(INVALID)?;
            paragraphs(item.body(app, story).ok_or(INVALID)?)
        }
        _ => {
            // Reuse the full post already fetched for the tile. Older links
            // still need the exact publication date if they leave the feed.
            if let Some(data) = steam_feed(app) {
                if let Some(body) = steam_body(&data["appnews"], app, story) {
                    return paragraphs(body);
                }
            }
            // ISteamNews enddate is exclusive and maxlength=0 requests full content.
            let end = story.timestamp + 1;
            let path = format!("/ISteamNews/GetNewsForApp/v2/?appid={app}&count=5&maxlength=0&feeds=steam_community_announcements&l=russian&enddate={end}");
            let data = public_json("api.steampowered.com", &path)?;
            paragraphs(steam_body(&data["appnews"], app, story).ok_or(INVALID)?)
        }
    }
}

pub(crate) fn steam_body<'a>(feed: &'a Value, app: u32, story: &Story) -> Option<&'a str> {
    if app == 0 || feed["appid"].as_u64()? != u64::from(app) {
        return None;
    }
    let steam = source(app, &story.link)?;
    feed["newsitems"]
        .as_array()?
        .iter()
        .take(5)
        .find_map(|row| {
            let url = row["url"]
                .as_str()?
                .trim()
                .replacen("http://", "https://", 1);
            if row["appid"].as_u64()? != u64::from(app)
                || row["date"].as_u64()? != story.timestamp
                || row["feedname"] != "steam_community_announcements"
                || url != story.link
            {
                return None;
            }
            if let Source::SteamPost(id) = steam {
                if positive_id(row["gid"].as_str()?)? != id {
                    return None;
                }
            }
            row["contents"].as_str().filter(|s| !s.trim().is_empty())
        })
}

fn epic_body<'a>(row: &'a Value, slug: &str, story: &Story) -> Option<&'a str> {
    let date = row["date"]
        .as_str()?
        .parse::<jiff::Timestamp>()
        .ok()?
        .as_second();
    if row["slug"].as_str()? != slug || date != story.timestamp as i64 {
        return None;
    }
    // Epic's blog has no Steam app ID. Match the same title that associated
    // this article with the Epic game when the library feed was built.
    if headline(row["title"].as_str()?)? != headline(&story.title)? {
        return None;
    }
    row["content"].as_str()
}

fn headline(raw: &str) -> Option<String> {
    let rows = paragraphs(raw).ok()?;
    Some(
        rows.iter()
            .map(|p| match p {
                Paragraph::Heading(s) | Paragraph::Text(s) | Paragraph::Bullet(s) => s.as_str(),
                Paragraph::Illustration { .. } => "",
            })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

pub fn title(raw: &str) -> String {
    let Some(mut text) = headline(raw) else {
        return "Новость".into();
    };
    let mut chars = text.char_indices();
    if let Some((at, _)) = chars.nth(359) {
        if chars.next().is_some() {
            text.truncate(at);
            text.push('…');
        }
    }
    text
}

pub(crate) fn decoded(raw: &str) -> String {
    let mut out = String::new();
    let mut pieces = raw.split('&');
    out.push_str(pieces.next().unwrap_or_default());
    for tail in pieces {
        let (ch, rest) = decode_entity(tail).unwrap_or(('&', tail));
        out.push(ch);
        out.push_str(rest);
    }
    out
}

fn decode_entity(tail: &str) -> Option<(char, &str)> {
    let n = tail.as_bytes().iter().take(13).position(|&b| b == b';')?;
    let code = &tail[..n];
    let ch = match code {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" | "ensp" | "emsp" => ' ',
        "ndash" | "mdash" => '-',
        "hellip" => '…',
        "laquo" => '«',
        "raquo" => '»',
        "bull" => '•',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        _ => {
            let digits = code.strip_prefix('#')?;
            let value = match digits.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => digits.parse().ok()?,
            };
            char::from_u32(value)?
        }
    };
    Some((ch, &tail[n + 1..]))
}

#[derive(Default)]
struct Body {
    line: String,
    rows: Vec<Paragraph>,
    chars: usize,
    clipped: bool,
    compact_guide: bool,
    summary: Option<String>,
}

#[derive(Clone, Copy)]
enum Kind {
    Heading,
    Text,
    Bullet,
}

impl Body {
    fn line_break(&mut self, kind: Kind) {
        if self.summary.is_some() {
            self.line.push('\n');
        } else {
            self.flush(kind);
        }
    }

    fn flush(&mut self, kind: Kind) {
        let safe_word = |word: &&str| {
            !word.contains("://")
                && !word.starts_with("www.")
                && !word.contains("{STEAM_CLAN_IMAGE}")
        };
        if let Some(summary) = &mut self.summary {
            // Profile text has its own character budget. Keep explicit blank
            // lines and let the profile wrap prose at the actual panel width.
            if !self.line.is_empty() {
                if !summary.is_empty() && !summary.ends_with('\n') && !self.line.starts_with('\n') {
                    summary.push('\n');
                }
                if matches!(kind, Kind::Bullet) {
                    summary.push_str("• ");
                }
                summary.extend(
                    self.line
                        .split_inclusive(char::is_whitespace)
                        .filter(safe_word),
                );
                self.line.clear();
            }
            return;
        }
        let mut line = self
            .line
            .split_whitespace()
            .filter(safe_word)
            .collect::<Vec<_>>()
            .join(" ");
        self.line.clear();
        // Steam tables and walkthroughs can use a separate div for every
        // short cell. Preserve the line breaks but share a layout block.
        // A heading or an illustration always starts its own block.
        let compact = self.compact_guide && !matches!(kind, Kind::Heading);
        if compact && !line.is_empty() {
            if matches!(kind, Kind::Bullet) {
                line.insert_str(0, "• ");
            }
            if let Some(Paragraph::Text(previous)) = self.rows.last_mut() {
                let extra = 1 + line.chars().take(ROW_CHARS).count();
                if self.chars + extra <= MAX_CHARS
                    && previous.chars().count() + extra <= ROW_CHARS
                    && previous.lines().count() < 24
                {
                    previous.push('\n');
                    previous.push_str(&line);
                    self.chars += extra;
                    return;
                }
            }
        }
        let mut text = line.as_str();
        let mut style = kind;
        while !text.is_empty() {
            if self.rows.len() >= MAX_ROWS - 1 || self.chars >= MAX_CHARS {
                self.clipped = true;
                return;
            }
            let limit = ROW_CHARS.min(MAX_CHARS - self.chars);
            let end = text.char_indices().nth(limit).map_or(text.len(), |(n, _)| {
                text[..n]
                    .rfind(char::is_whitespace)
                    .filter(|&p| p > n / 2)
                    .unwrap_or(n)
            });
            let part = &text[..end];
            self.chars += part.chars().count();
            self.rows.push(match style {
                _ if compact => Paragraph::Text(part.into()),
                Kind::Heading => Paragraph::Heading(part.into()),
                Kind::Bullet => Paragraph::Bullet(part.into()),
                Kind::Text => match part.strip_prefix("• ").or_else(|| part.strip_prefix("- ")) {
                    Some(bullet) => Paragraph::Bullet(bullet.into()),
                    None => Paragraph::Text(part.into()),
                },
            });
            style = Kind::Text;
            text = text[end..].trim_start();
        }
    }
}

const BB: &[&str] = &[
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "b",
    "u",
    "i",
    "strike",
    "p",
    "br",
    "hr",
    "url",
    "img",
    "previewyoutube",
    "video",
    "quote",
    "list",
    "olist",
    "*",
    "table",
    "tr",
    "th",
    "td",
    "spoiler",
    "code",
    "noparse",
    "color",
    "float",
    "doclink",
    "expand",
    "small",
];

pub(crate) fn paragraphs(raw: &str) -> Result<Vec<Paragraph>, &'static str> {
    read_rows(raw, false)
}

pub(crate) fn guide_paragraphs(raw: &str) -> Result<Vec<Paragraph>, &'static str> {
    read_rows(raw, true)
}

fn read_rows(raw: &str, guide: bool) -> Result<Vec<Paragraph>, &'static str> {
    let mut body = Body::default();
    parse_body(raw, &mut body, guide)?;
    // Retry once only when the block limit would omit later sections or
    // their illustrations while the guide still fits the text budget.
    if guide && body.rows.len() >= MAX_ROWS - 2 && body.chars < MAX_CHARS {
        body = Body {
            compact_guide: true,
            ..Default::default()
        };
        parse_body(raw, &mut body, true)?;
    }
    if body.clipped {
        body.rows.push(Paragraph::Text(
            "Показана часть статьи. Полная версия доступна в источнике.".into(),
        ));
    }
    if body.rows.is_empty() {
        return Err(NO_TEXT);
    }
    Ok(body.rows)
}

pub(crate) fn profile_summary(raw: &str, limit: usize) -> String {
    let mut body = Body {
        summary: Some(String::new()),
        ..Default::default()
    };
    if raw.len() > 128 * 1024 || parse_body(raw, &mut body, false).is_err() {
        return String::new();
    }
    let mut text = body.summary.unwrap_or_default();
    text.retain(|c| !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'));
    if let Some((pos, _)) = text.char_indices().nth(limit) {
        text.truncate(pos);
        text.push('…');
    }
    text
}

fn parse_body(raw: &str, body: &mut Body, guide: bool) -> Result<(), &'static str> {
    if raw.len() > 512 * 1024 {
        return Err(TOO_LARGE);
    }
    // Only literal Steam anchors in the original guide can supply images.
    // HTML entities, BBCode and prose can never manufacture an image offset.
    let (source, mut illustrations) = if guide {
        crate::guides::illustrations(raw)
    } else {
        (decoded(raw), Default::default())
    };
    let mut input = source.as_str();
    let mut style = Kind::Text;
    let mut hidden = Vec::new();
    let mut literal = Vec::new();
    let mut image_count = 0;
    while let Some(c) = input.chars().next() {
        if body.clipped {
            break;
        }
        if c == '\u{fffc}' && !illustrations.is_empty() {
            if let Some(image) = illustrations.remove(&(source.len() - input.len())) {
                input = &input[c.len_utf8()..];
                if hidden.is_empty() && literal.is_empty() && image_count < 32 {
                    body.flush(style);
                    if !body.clipped && body.rows.len() < MAX_ROWS - 2 {
                        body.rows.push(image);
                        image_count += 1;
                    }
                } else if hidden.is_empty() {
                    body.line.push(' ');
                }
                continue;
            }
        }
        input = &input[c.len_utf8()..];
        if matches!(c, '[' | '<') {
            let close = if c == '[' { b']' } else { b'>' };
            if let Some(end) = input
                .as_bytes()
                .iter()
                .take(4096)
                .position(|&b| b == close || b == c as u8)
                .filter(|&n| input.as_bytes()[n] == close)
            {
                let tag = input[..end].trim();
                let closing = tag.starts_with('/');
                let name = tag
                    .trim_start_matches('/')
                    .split(['=', ' ', '/', '\n', '\t'])
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let html = c == '<'
                    && name
                        .as_bytes()
                        .first()
                        .is_some_and(|&ch| ch.is_ascii_alphabetic() || ch == b'!');
                if html || (c == '[' && BB.contains(&name.as_str())) {
                    input = &input[end + 1..];
                    if let Some(last) = hidden.last() {
                        if *last == name {
                            if closing {
                                hidden.pop();
                            } else {
                                hidden.push(name);
                            }
                        }
                        continue;
                    }
                    let spoiler = name == "spoiler"
                        || (matches!(name.as_str(), "span" | "div")
                            && tag.to_ascii_lowercase().contains("spoiler"));
                    if !closing
                        && (spoiler
                            || (guide
                                && html
                                && matches!(
                                    name.as_str(),
                                    "div"
                                        | "span"
                                        | "section"
                                        | "a"
                                        | "p"
                                        | "figure"
                                        | "li"
                                        | "blockquote"
                                )
                                && crate::guides::hidden(tag))
                            || matches!(
                                name.as_str(),
                                "script"
                                    | "style"
                                    | "iframe"
                                    | "video"
                                    | "audio"
                                    | "previewyoutube"
                            )
                            || (c == '[' && name == "img"))
                    {
                        if spoiler {
                            body.line.push_str("[спойлер]");
                        }
                        if !tag.ends_with('/') {
                            hidden.push(name);
                        }
                        continue;
                    }
                    if guide {
                        let code = matches!(name.as_str(), "pre" | "code" | "noparse")
                            || (html
                                && matches!(name.as_str(), "div" | "span")
                                && tag.to_ascii_lowercase().contains("bb_code"));
                        let matches = literal
                            .last()
                            .is_some_and(|(syntax, element)| *syntax == c && element == &name);
                        if closing && matches {
                            literal.pop();
                        } else if !closing && (code || matches) && !tag.ends_with('/') {
                            literal.push((c, name.clone()));
                        }
                    }
                    match name.as_str() {
                        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                            body.flush(style);
                            style = if closing { Kind::Text } else { Kind::Heading };
                        }
                        "li" | "*" => {
                            body.flush(style);
                            style = if closing { Kind::Text } else { Kind::Bullet };
                        }
                        "ol" | "ul" | "list" | "olist" => {
                            body.flush(style);
                            style = Kind::Text;
                        }
                        "br" => {
                            body.line_break(style);
                            if body.summary.is_some() {
                                input = input
                                    .strip_prefix("\r\n")
                                    .or_else(|| input.strip_prefix('\n'))
                                    .unwrap_or(input);
                            }
                        }
                        "p" | "div" | "hr" | "tr" | "quote" | "blockquote" | "section" => {
                            body.flush(style)
                        }
                        "td" | "th" | "img" => body.line.push(' '),
                        _ => {}
                    }
                    continue;
                }
            }
        }
        if !hidden.is_empty() {
            continue;
        }
        // Decoded examples such as &lt;/span&gt; must never close a
        // spoiler or code block and expose an illustration that follows.
        let c = if guide && c == '&' {
            let (value, rest) = decode_entity(input).unwrap_or((c, input));
            input = rest;
            value
        } else {
            c
        };
        match c {
            '\n' => body.line_break(style),
            '\r' if body.summary.is_some() => {
                input = input.strip_prefix('\n').unwrap_or(input);
                body.line_break(style);
            }
            '\t' if body.summary.is_some() => body.line.push(c),
            '\u{200b}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' => {}
            _ if c.is_control() => body.line.push(' '),
            _ => body.line.push(c),
        }
    }
    body.flush(style);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn story(link: &str) -> Story {
        Story {
            featured: None,
            timestamp: 1_700_000_000,
            title: "Игры & дополнения".into(),
            link: link.into(),
            date: String::new(),
            image: None,
        }
    }

    #[test]
    fn exact_sources_only() {
        let direct = story("https://store.steampowered.com/news/app/730/view/123");
        assert!(official_url(730, &direct).is_some());
        assert!(official_url(440, &direct).is_none());
        assert!(official_url(0, &direct).is_none());
        for link in [
            "https://steamcommunity.com/ogg/730/announcements/detail/1#fragment",
            "https://store.steampowered.com@other.test/news/app/730/view/123",
            "https://steamstore-a.akamaihd.net/news/externalpost/feed/321",
            "http://store.steampowered.com/news/app/730/view/123",
            "https://store.steampowered.com/news/app/730/view/%2e%2e",
        ] {
            assert!(official_url(730, &story(link)).is_none());
        }
        for slug in ["", "a/b", "one?url=x", "a%2fb", "..", "x\r\n"] {
            let item = story(&format!("https://store.epicgames.com/ru/news/{slug}"));
            assert!(official_url(0, &item).is_none());
        }
    }

    #[test]
    fn steam_matches_the_post_not_the_first_item() {
        let item = story(
            "https://steamstore-a.akamaihd.net/news/externalpost/steam_community_announcements/123",
        );
        let row = json!({"url":item.link,"date":item.timestamp,"gid":"123","appid":730,
            "feedname":"steam_community_announcements","contents":"полный текст"});
        let mut feed = json!({"appid":730,"newsitems":[{"url":"other"},row]});
        let find = |obj: &Value| steam_body(obj, 730, &item).map(str::to_owned);
        assert_eq!(find(&feed).as_deref(), Some("полный текст"));
        for (field, bad) in [
            ("gid", json!("124")),
            ("date", json!(0)),
            ("appid", json!(440)),
            ("feedname", json!("third_party")),
            ("url", json!("https://other.test")),
        ] {
            feed["newsitems"][1] = row.clone();
            feed["newsitems"][1][field] = bad;
            assert!(find(&feed).is_none());
        }
    }

    #[test]
    fn epic_requires_matching_story_and_date() {
        let mut item = story("https://store.epicgames.com/ru/news/game-update");
        let row = json!({"title":"Игры &amp; дополнения","slug":"game-update",
            "date":"2023-11-14T22:13:20.000Z","content":"<p>Новость</p>"});
        assert_eq!(
            epic_body(&row, "game-update", &item),
            Some("<p>Новость</p>")
        );
        assert!(epic_body(&row, "other", &item).is_none());
        item.timestamp += 1;
        assert!(epic_body(&row, "game-update", &item).is_none());
        item.timestamp -= 1;
        item.title = "Другая игра".into();
        assert!(epic_body(&row, "game-update", &item).is_none());
    }

    #[test]
    fn headline_is_single_line_and_bounded() {
        assert_eq!(
            title("<h3>Игры</h3>\n&amp; [b]DLC[/b]<li>Новое</li>"),
            "Игры & DLC Новое"
        );
        assert_eq!(title("[img]hidden[/img]"), "Новость");
        let long = title(&"ж".repeat(420));
        assert_eq!(long.chars().count(), 360);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn steam_list_wrappers_and_epic_html_preserve_structure_without_embeds() {
        let bb = paragraphs("[img]{STEAM_CLAN_IMAGE}/a.jpg[/img][h2]Обновление[/h2][list][*][p]Первое[/p][/*][*]Второе[/list][p]См. [url=https://other.test]детали[/url][/p]").unwrap();
        assert!(
            matches!(bb.as_slice(), [Paragraph::Heading(a),Paragraph::Bullet(b),Paragraph::Bullet(c),Paragraph::Text(d)]
            if a=="Обновление" && b=="Первое" && c=="Второе" && d=="См. детали")
        );
        let html = paragraphs("<h2>Патч &amp; DLC</h2><p>До<br/>и после</p><script>hidden</script><iframe src='https://other.test'>x</iframe><ul><li>&#x0418;гра</li></ul>").unwrap();
        assert!(
            matches!(html.as_slice(), [Paragraph::Heading(a),Paragraph::Text(b),Paragraph::Text(c),Paragraph::Bullet(d)]
            if a=="Патч & DLC" && b=="До" && c=="и после" && d=="Игра")
        );
        assert_eq!(
            paragraphs("[previewyoutube=abc][/previewyoutube]").unwrap_err(),
            NO_TEXT
        );
    }

    #[test]
    fn compact_guides_keep_row_character_and_render_limits() {
        for line in ["Я<br>".to_owned(), format!("{}<br>", "Я".repeat(220))] {
            let text = line.repeat(if line.len() < 10 { 5000 } else { 300 });
            let rows = guide_paragraphs(&text).unwrap();
            assert!(rows.len() <= MAX_ROWS);
            assert!(matches!(rows.last(), Some(Paragraph::Text(s)) if s.contains("часть статьи")));
            let mut chars = 0;
            for row in &rows[..rows.len() - 1] {
                let Paragraph::Text(s) = row else {
                    panic!("expected text");
                };
                assert!(s.chars().count() <= ROW_CHARS && s.lines().count() <= 24);
                chars += s.chars().count();
            }
            assert!(chars <= MAX_CHARS);
        }
    }

    #[test]
    fn long_unicode_text_is_bounded_and_marked() {
        let rows = paragraphs(&"☀".repeat(MAX_CHARS + 1)).unwrap();
        assert!(rows.len() <= MAX_ROWS);
        assert!(matches!(rows.last(), Some(Paragraph::Text(s)) if s.contains("часть статьи")));
        assert!(rows
            .iter()
            .all(|row| matches!(row, Paragraph::Text(s) if s.chars().count()<=ROW_CHARS)));
        assert_eq!(
            paragraphs(&".".repeat(512 * 1024 + 1)).unwrap_err(),
            TOO_LARGE
        );
    }

    #[test]
    #[ignore = "public Steam and Epic Games posts without signing in"]
    fn live_articles() {
        for (app, feed) in [(730, network::news(730)), (0, network::epic_news())] {
            assert!(
                feed.iter()
                    .take(3)
                    .any(|s| read(app, s).is_ok_and(|rows| !rows.is_empty())),
                "no readable public post for {app}"
            );
        }
    }
}
