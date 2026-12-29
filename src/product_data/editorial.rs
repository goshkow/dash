//! Steam's detailed_description includes developer promotions preceding about_the_game.
//! Keep the order supplied by Steam. Only supported text and catalog media become UI.
use super::{text, valid_link};
use crate::article_data::decoded;
use serde_json::Value;
use std::{ops::Range, sync::Arc};

#[derive(Clone, Debug, Default)]
pub struct Story(pub Arc<Vec<Block>>);

#[derive(Clone, Debug)]
pub enum Block {
    Copy(CopyBlock),
    Art(Artwork),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    Section,
    Heading,
    #[default]
    Body,
    Item(Option<u16>),
    Subitem,
}

#[derive(Clone, Debug, Default)]
pub struct CopyBlock {
    pub role: Role,
    pub text: String,
    pub emphasis: Vec<Emphasis>,
}

#[derive(Clone, Debug)]
pub struct Emphasis {
    pub range: Range<usize>,
    pub bold: bool,
    pub italic: bool,
}

#[derive(Clone, Debug)]
pub struct Artwork {
    pub poster: String,
    pub sources: Vec<String>,
    pub width: u16,
    pub height: u16,
}

const MAX_SOURCE: usize = 512 * 1024;
const MAX_BLOCKS: usize = 320;

pub fn parse(game: &Value) -> Story {
    let detailed = text(&game["detailed_description"]);
    let main = if detailed.is_empty() || detailed.len() > MAX_SOURCE {
        text(&game["about_the_game"])
    } else {
        detailed
    };
    let mut blocks = Vec::new();
    // Some responses supply promotional copy separately. The normal response
    // already includes the sections, with one final h1 introducing the game.
    for (key, value) in game
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.starts_with("special_"))
        .take(6)
    {
        let body = if value.is_string() {
            text(value)
        } else {
            text(&value["description"])
        };
        if body.is_empty()
            || body.len() > MAX_SOURCE
            || main.contains(body)
            || key.ends_with("_title")
        {
            continue;
        }
        let title = text(&value["title"]);
        let start = blocks.len();
        parse_html(body, &mut blocks);
        if blocks.len() > start && !title.is_empty() && title.len() < 1024 && !body.contains(title)
        {
            blocks.insert(start, section(&decoded(title)));
        }
    }
    let start = blocks.len();
    if main.len() <= MAX_SOURCE {
        parse_html(main, &mut blocks);
    }
    if blocks.len() > start && !matches!(&blocks[start], Block::Copy(c) if c.role == Role::Section)
    {
        blocks.insert(start, section("Об игре"));
    }
    Story(Arc::new(blocks))
}

fn section(title: &str) -> Block {
    Block::Copy(CopyBlock {
        role: Role::Section,
        text: title.into(),
        ..Default::default()
    })
}

// Steam markup mixes quoted attributes, unquoted pixel dimensions and HTML
// boolean attributes. Read exact attribute names, never e.g. data-big-src for src.
fn attribute<'a>(mut attrs: &'a str, name: &str) -> Option<&'a str> {
    loop {
        attrs = attrs.trim_start();
        let n = attrs.find(|c: char| c.is_whitespace() || c == '=')?;
        let key = &attrs[..n];
        attrs = attrs[n..].trim_start();
        let Some(value) = attrs.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let field;
        if let Some(q @ ('"' | '\'')) = value.chars().next() {
            let end = value[1..].find(q)? + 1;
            field = &value[1..end];
            attrs = &value[end + 1..];
        } else {
            let end = value.find(char::is_whitespace).unwrap_or(value.len());
            field = &value[..end];
            attrs = &value[end..];
        }
        if key.eq_ignore_ascii_case(name) {
            return Some(field);
        }
    }
}

fn media_url(attrs: &str, name: &str, movie: bool) -> Option<String> {
    let url = decoded(attribute(attrs, name)?);
    if !valid_link(&url, movie) || url.chars().any(char::is_control) {
        return None;
    }
    let uri = url::Url::parse(&url).ok()?;
    let ext = uri.path().rsplit_once('.')?.1.to_ascii_lowercase();
    let supported = if movie {
        matches!(ext.as_str(), "mp4" | "webm")
    } else {
        matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif"
        )
    };
    (supported && uri.host_str()?.ends_with(".steamstatic.com")).then_some(url)
}

impl Artwork {
    fn new(attrs: &str, movie: bool) -> Self {
        let dim = |key| {
            attribute(attrs, key)?
                .parse::<u16>()
                .ok()
                .filter(|n| (1..=16384).contains(n))
        };
        let (width, height) = dim("width").zip(dim("height")).unwrap_or((960, 540));
        let poster = if movie {
            media_url(attrs, "poster", false)
        } else {
            // Some descriptions expose a larger original alongside the inline image.
            media_url(attrs, "data-big-src", false).or_else(|| media_url(attrs, "src", false))
        }
        .unwrap_or_default();
        let mut art = Self {
            poster,
            sources: vec![],
            width,
            height,
        };
        if movie {
            art.source(attrs)
        }
        art
    }

    fn source(&mut self, attrs: &str) {
        if let Some(url) = media_url(attrs, "src", true) {
            if self.sources.len() < 4 && !self.sources.contains(&url) {
                if url.split('?').next().is_some_and(|s| s.ends_with(".mp4")) {
                    self.sources.insert(0, url);
                } else {
                    self.sources.push(url);
                }
            }
        }
    }
}

#[derive(Default)]
struct Line {
    copy: CopyBlock,
    space: bool,
    bold: bool,
    italic: bool,
}

impl Line {
    fn append(&mut self, raw: &str) {
        let start = self.copy.text.len();
        for ch in decoded(raw).chars() {
            if ch.is_whitespace() || ch.is_control() {
                self.space = true;
            } else if !matches!(ch, '\u{200b}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
            {
                if self.space && !self.copy.text.is_empty() {
                    self.copy.text.push(' ');
                }
                self.space = false;
                self.copy.text.push(ch);
            }
        }
        let end = self.copy.text.len();
        if start < end && (self.bold || self.italic) {
            self.copy.emphasis.push(Emphasis {
                range: start..end,
                bold: self.bold,
                italic: self.italic,
            });
        }
    }
    fn flush(&mut self, blocks: &mut Vec<Block>) {
        self.space = false;
        if self.copy.text.is_empty() || blocks.len() >= MAX_BLOCKS {
            return;
        }
        let mut copy = std::mem::take(&mut self.copy);
        self.copy.role = copy.role;
        // Some editions encode lists as paragraphs with '-' and '--' markers.
        if let Some(prefix) = ["• ", "- ", "– ", "-- "]
            .into_iter()
            .find(|p| copy.role == Role::Body && copy.text.starts_with(*p))
        {
            copy.role = if prefix == "-- " {
                Role::Subitem
            } else {
                Role::Item(None)
            };
            let skip = prefix.len();
            copy.text.drain(..skip);
            for emphasis in &mut copy.emphasis {
                emphasis.range = emphasis.range.start.saturating_sub(skip)
                    ..emphasis.range.end.saturating_sub(skip);
            }
            copy.emphasis.retain(|e| !e.range.is_empty());
        }
        blocks.push(Block::Copy(copy));
    }
}

fn parse_html(mut html: &str, blocks: &mut Vec<Block>) {
    let mut line = Line::default();
    let mut lists = Vec::<Option<u16>>::new();
    let mut video: Option<Artwork> = None;
    let mut hidden = None;
    while !html.is_empty() && blocks.len() < MAX_BLOCKS {
        let n = html.find('<').unwrap_or(html.len());
        if n != 0 && hidden.is_none() && video.is_none() {
            line.append(&html[..n]);
        }
        let Some(rest) = html[n..].strip_prefix('<') else {
            break;
        };
        let Some(end) = rest.as_bytes().iter().take(8192).position(|ch| *ch == b'>') else {
            break;
        };
        let tag = rest[..end].trim().trim_end_matches('/');
        html = &rest[end + 1..];
        let close = tag.starts_with('/');
        let tag = tag.trim_start_matches('/');
        let (name, attrs) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
        let name = name.to_ascii_lowercase();
        if let Some(skip) = &hidden {
            if close && skip == &name {
                hidden = None;
            }
            continue;
        }
        if let Some(art) = &mut video {
            if name == "source" && !close {
                art.source(attrs);
            }
            if name == "video" && close {
                let art = video.take().unwrap();
                if !art.poster.is_empty() || !art.sources.is_empty() {
                    blocks.push(Block::Art(art));
                }
            }
            continue;
        }
        match name.as_str() {
            "script" | "style" | "iframe" | "audio" if !close => hidden = Some(name),
            "strong" | "b" => line.bold = !close,
            "em" | "i" => line.italic = !close,
            "p" | "div" | "br" | "hr" | "tr" | "blockquote" | "section" => line.flush(blocks),
            "td" | "th" => line.space = true,
            "ul" | "ol" => {
                line.flush(blocks);
                line.copy.role = Role::Body;
                if close {
                    lists.pop();
                } else {
                    lists.push((name == "ol").then_some(0));
                }
            }
            "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                line.flush(blocks);
                line.copy.role = match name.as_str() {
                    _ if close => Role::Body,
                    "li" if lists.len() > 1 => Role::Subitem,
                    "li" => Role::Item(lists.last_mut().and_then(Option::as_mut).map(|n| {
                        *n = n.saturating_add(1);
                        *n
                    })),
                    "h1" => Role::Section,
                    _ => Role::Heading,
                };
            }
            "img" | "video" if !close => {
                line.flush(blocks);
                let art = Artwork::new(attrs, name == "video");
                if name == "video" {
                    video = Some(art);
                } else if !art.poster.is_empty() {
                    blocks.push(Block::Art(art));
                }
            }
            _ => {}
        }
    }
    line.flush(blocks);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn illustrated_copy_prefers_the_validated_original() {
        let art = Artwork::new(
            r#"data-big-src="https://shared.fastly.steamstatic.com/original.avif?t=8"
               src="https://shared.fastly.steamstatic.com/thumb.jpg" width=610 height=2134"#,
            false,
        );
        assert!(art.poster.ends_with("/original.avif?t=8"));
        assert_eq!((art.width, art.height), (610, 2134));
    }
    use serde_json::json;

    #[test]
    fn edition_art_lists_and_video_keep_their_order() {
        let body = r#"<h1>Vault &amp; Deluxe</h1><p><span class="bb_img_ctn">
            <img class="bb_img" data-big-src="https://invalid.example/photo.png"
                 src="https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/7/extras/1.avif?t=8"
                 width=616 height=670 /></span></p><br><h1>Об игре</h1>
            <h2>Особенности</h2><ol><li><p>Для <strong>друзей</strong>.</p></li><li>Гонки</li></ol>
            <video class="bb_img" autoplay muted loop playsinline poster='https://shared.fastly.steamstatic.com/poster.avif' width=1170 height=450>
            <source src="https://shared.fastly.steamstatic.com/1.webm?t=1">
            <source src="https://shared.fastly.steamstatic.com/1.mp4?t=1">
            <source src="https://shared.fastly.steamstatic.com/1.mp4?t=1"></video>"#;
        let story = parse(&json!({"detailed_description":body,"about_the_game":"Гонки"}));
        let [Block::Copy(title), Block::Art(cover), Block::Copy(about), Block::Copy(heading), Block::Copy(first), Block::Copy(second), Block::Art(clip)] =
            story.0.as_slice()
        else {
            panic!("{story:?}")
        };
        assert_eq!(
            (title.role, title.text.as_str()),
            (Role::Section, "Vault & Deluxe")
        );
        assert_eq!((cover.width, cover.height), (616, 670));
        assert!(cover.poster.ends_with("/1.avif?t=8"));
        assert_eq!(about.text, "Об игре");
        assert_eq!(heading.role, Role::Heading);
        assert_eq!(first.role, Role::Item(Some(1)));
        assert_eq!(first.text[first.emphasis[0].range.clone()].trim(), "друзей");
        assert_eq!(second.role, Role::Item(Some(2)));
        assert_eq!((clip.width, clip.height), (1170, 450));
        assert!(clip.poster.ends_with("poster.avif"));
        assert_eq!(clip.sources.len(), 2);
        assert!(clip.sources[0].ends_with("mp4?t=1"));
    }

    #[test]
    fn invalid_embeds_and_untrusted_media_stay_out_of_the_story() {
        let html = r#"<script><img src="https://shared.akamai.steamstatic.com/file.jpg">hidden</script>
            <img src='http://shared.fastly.steamstatic.com/file.jpg'>
            <img src='https://cdn1.epicgames.com/file.jpg'>
            <img src='https://example.net@shared.akamai.steamstatic.com/file.jpg'>
            <video><source src='https://shared.akamai.steamstatic.com.evil.example/file.mp4'></video>
            <iframe>hidden</iframe><img src="truncated"#;
        assert!(parse(&json!({"detailed_description":html})).0.is_empty());
        let story = parse(&json!({
            "special_offer":{"title":"Анонс","description":"Новый режим"},
            "about_the_game":"<p>• <i>Зима</i>&nbsp;2026<br>-- Карта</p>"
        }));
        let [Block::Copy(title), _, Block::Copy(about), Block::Copy(item), Block::Copy(nested)] =
            story.0.as_slice()
        else {
            panic!()
        };
        assert_eq!(title.text, "Анонс");
        assert_eq!(about.text, "Об игре");
        assert_eq!(item.role, Role::Item(None));
        assert_eq!(item.text, "Зима 2026");
        assert_eq!(item.text[item.emphasis[0].range.clone()].trim(), "Зима");
        assert_eq!(
            (nested.role, nested.text.as_str()),
            (Role::Subitem, "Карта")
        );
    }

    #[test]
    #[ignore = "public Steam appdetails, no account"]
    fn live_editorial() {
        let doc = crate::library::network::storefront_get(
            "store.steampowered.com",
            "/api/appdetails?appids=1091500&cc=us&l=russian",
        )
        .expect("Steam appdetails");
        let story = parse(&doc["1091500"]["data"]);
        assert!(story
            .0
            .iter()
            .any(|b| matches!(b, Block::Art(a) if !a.poster.is_empty() && a.sources.is_empty())));
        assert!(story
            .0
            .iter()
            .any(|b| matches!(b, Block::Art(a) if !a.sources.is_empty() && !a.poster.is_empty())));
    }
}
