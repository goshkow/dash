//! Public Steam Community guides. Steamworks QueryFiles requires a key, so
//! request the anonymous app listing and individual guide pages instead.
//! Only the numeric app and file IDs are ever used to construct requests.
use crate::{
    article_data::{self, Paragraph},
    native,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Language {
    #[default]
    Russian,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Sort {
    #[default]
    Popular,
    Recent,
}

#[derive(Clone, Debug)]
pub struct Guide {
    pub id: u64,
    pub title: String,
    pub author: String,
    pub image: Option<String>,
    pub summary: String,
}

#[derive(Clone, Debug, Default)]
pub struct Batch {
    pub rows: Vec<Guide>,
    pub more: bool,
}

const INVALID: &str = "Не удалось подтвердить, что руководство относится к этой игре.";
const UNAVAILABLE: &str = "Steam не вернул страницу руководств. Попробуйте позже.";
const RESTRICTED: &str = "Для просмотра этих материалов Steam требует подтверждения возраста.";
const TOO_LARGE: &str = "Руководство слишком велико для просмотра в DASH.";
const NO_TEXT: &str = "В руководстве нет доступных текстовых разделов.";
const PAGE_LIMIT: usize = 4 * 1024 * 1024;
const TEXT_LIMIT: usize = 512 * 1024;

fn public_page(path: &str) -> Result<String, &'static str> {
    let data = native::fetch_progress(
        "steamcommunity.com",
        path,
        false,
        Some(PAGE_LIMIT + 1),
        |_| {},
    )
    .ok_or(UNAVAILABLE)?;
    if data.len() > PAGE_LIMIT {
        return Err(TOO_LARGE);
    }
    String::from_utf8(data).map_err(|_| UNAVAILABLE)
}

fn list_path(
    app: u32,
    page: usize,
    language: Language,
    sort: Sort,
) -> Result<String, &'static str> {
    if app == 0 {
        return Err(INVALID);
    }
    let page = page.checked_add(1).ok_or(INVALID)?;
    let order = match sort {
        Sort::Popular => "trend",
        Sort::Recent => "mostrecent",
    };
    let tags = match language {
        Language::Russian => "&requiredtags%5B0%5D=russian",
        Language::All => "",
    };
    Ok(format!(
        "/app/{app}/guides/?browsefilter={order}&browsesort={order}&p={page}{tags}&l=russian"
    ))
}

pub fn list(app: u32, page: usize, language: Language, sort: Sort) -> Result<Batch, &'static str> {
    let path = list_path(app, page, language, sort)?;
    listing(&public_page(&path)?, app, page + 1)
}

pub fn read(app: u32, id: u64) -> Result<Vec<Paragraph>, &'static str> {
    if app == 0 || id == 0 {
        return Err(INVALID);
    }
    read_profile(app, id).map(|(_, text)| text)
}

// A featured guide on a profile can publish just the file ID. In that case
// determine the game only from the active tab in the matching Steam response.
pub(crate) fn read_profile(app: u32, id: u64) -> Result<(u32, Vec<Paragraph>), &'static str> {
    if id == 0 {
        return Err(INVALID);
    }
    let html = public_page(&format!("/sharedfiles/filedetails/?id={id}&l=russian"))?;
    profile_sections(&html, app, id)
}

fn profile_sections(html: &str, app: u32, id: u64) -> Result<(u32, Vec<Paragraph>), &'static str> {
    let app = if app == 0 {
        elements(html, "a", "apphub_sectionTab")
            .find(|(t, _)| has(t, "active"))
            .and_then(|(t, _)| attr(t, "href"))
            .and_then(|url| url.strip_prefix("https://steamcommunity.com/app/"))
            .and_then(|s| s.strip_suffix("/guides/"))
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&n| n > 0)
            .ok_or(INVALID)?
    } else {
        app
    };
    sections(html, app, id).map(|text| (app, text))
}

// Steam's templates use nested divs, quoted attributes and embedded JS. Keep
// only matching element bodies, skipping comments, script and style contents.
pub(crate) fn tag<'a>(html: &mut &'a str) -> Option<(&'a str, &'a str)> {
    // Steam tooltips can contain literal <br> before class or hidden. Keep
    // the original suffix for balanced extraction, including skipped scripts.
    let source = *html;
    let opening = crate::discussions::next_tag(html)?.opening();
    let start = source.len() - html.len() - opening.len();
    Some((&source[start..], &opening[1..opening.len() - 1]))
}

pub(crate) fn attr<'a>(raw: &'a str, name: &str) -> Option<&'a str> {
    let (_, mut rest) = raw.split_once(char::is_whitespace)?;
    while let Some((key, tail)) = rest.trim_start().split_once('=') {
        let mut chars = tail.trim_start().chars();
        let quote = chars.next()?;
        if !matches!(quote, '\'' | '"') {
            return None;
        }
        let (value, tail) = chars.as_str().split_once(quote)?;
        if key.trim_end() == name {
            return Some(value);
        }
        rest = tail;
    }
    None
}

fn has(raw: &str, class: &str) -> bool {
    attr(raw, "class").is_some_and(|s| s.split_ascii_whitespace().any(|c| c == class))
}

// Read actual attributes, so a mention of "hidden" in an image's alt or
// title does not suppress it. HTML hidden is boolean even with a value.
pub(crate) fn hidden(raw: &str) -> bool {
    let raw = raw.trim_start_matches('<').trim_end_matches('>');
    let Some((_, mut rest)) = raw.split_once(char::is_whitespace) else {
        return false;
    };
    while !rest.trim_start().is_empty() {
        rest = rest.trim_start();
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(rest.len());
        if end == 0 {
            break;
        }
        let key = &rest[..end];
        if key.trim_end_matches('/').eq_ignore_ascii_case("hidden") {
            return true;
        }
        rest = rest[end..].trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let field;
        if let Some(q @ ('\'' | '"')) = value.chars().next() {
            let Some((v, tail)) = value[1..].split_once(q) else {
                break;
            };
            (field, rest) = (v, tail);
        } else {
            let end = value.find(char::is_whitespace).unwrap_or(value.len());
            (field, rest) = value.split_at(end);
        }
        if key.eq_ignore_ascii_case("class")
            && field.split_ascii_whitespace().any(|c| {
                matches!(
                    c,
                    "bb_spoiler"
                        | "spoiler"
                        | "hidden"
                        | "has_adult_content"
                        | "app_has_adult_content"
                )
            })
            || key.eq_ignore_ascii_case("aria-hidden") && field.trim().eq_ignore_ascii_case("true")
        {
            return true;
        }
        if key.eq_ignore_ascii_case("style")
            && field.split(';').any(|rule| {
                let Some((key, value)) = rule.split_once(':') else {
                    return false;
                };
                let value = value.split('!').next().unwrap_or_default().trim();
                key.trim().eq_ignore_ascii_case("display") && value.eq_ignore_ascii_case("none")
                    || key.trim().eq_ignore_ascii_case("visibility")
                        && value.eq_ignore_ascii_case("hidden")
            })
        {
            return true;
        }
    }
    false
}

pub(crate) fn elements<'a>(
    html: &'a str,
    name: &'static str,
    class: &'static str,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    select_elements(html, name, class, false)
}

fn visible<'a>(
    html: &'a str,
    name: &'static str,
    class: &'static str,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    select_elements(html, name, class, true)
}

fn select_elements<'a>(
    mut html: &'a str,
    name: &'static str,
    class: &'static str,
    visible_only: bool,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    std::iter::from_fn(move || loop {
        let (_, open) = tag(&mut html)?;
        let element = open.split_ascii_whitespace().next()?;
        // The extracted section loses its opening tag. Skip hidden sections
        // and their wrappers here, before passing the body to the reader.
        let skip = visible_only
            && matches!(element, "div" | "span" | "section" | "a" | "img")
            && hidden(open);
        if !skip && (element != name || !has(open, class)) {
            continue;
        }
        if element == "img" {
            if skip {
                continue;
            }
            return Some((open, ""));
        }
        let inside = html;
        let mut depth = 1;
        loop {
            let (start, raw) = tag(&mut html)?;
            let found = raw.split_ascii_whitespace().next()?;
            if found == element {
                depth += 1;
            }
            if found.strip_prefix('/') == Some(element) {
                depth -= 1;
                if depth == 0 {
                    if skip {
                        break;
                    }
                    return Some((open, &inside[..inside.len() - start.len()]));
                }
            }
        }
    })
}

fn check_app(html: &str, app: u32) -> Result<(), &'static str> {
    if html.contains("V_GetCookie( 'wants_mature_content_apps' )")
        || html.contains("id=\"agecheck_form\"")
    {
        return Err(RESTRICTED);
    }
    let url = format!("https://steamcommunity.com/app/{app}/guides/");
    let active = elements(html, "a", "apphub_sectionTab").find(|(t, _)| has(t, "active"));
    match active {
        Some((t, _)) if attr(t, "href") == Some(url.as_str()) => Ok(()),
        Some(_) => Err(INVALID),
        None => Err(UNAVAILABLE),
    }
}

pub(crate) fn picture(src: &str) -> Option<String> {
    let bare = src.split_once('?').map_or(src, |(url, _)| url);
    let path = bare
        .strip_prefix("https://images.steamusercontent.com/ugc/")?
        .strip_suffix('/')?;
    let (id, hash) = path.split_once('/')?;
    let number: u64 = id.parse().ok()?;
    (number != 0
        && id == number.to_string()
        && hash.len() == 40
        && hash.bytes().all(|c| c.is_ascii_hexdigit()))
    .then(|| bare.to_owned())
}

// Steam renders both thumbnail and full-size guide illustrations as
// <a class="modalContentLink"><img class="sharedFilePreviewImage …"></a>.
// Only retain their common canonical UGC URL, never the popup destination.
fn illustration(anchor: &crate::discussions::Tag<'_>, rest: &str) -> Option<(Paragraph, usize)> {
    let url = anchor.attr("href")?;
    if anchor.attr("class")?.trim() != "modalContentLink"
        || hidden(anchor.opening())
        || !url.starts_with("https://images.steamusercontent.com/ugc/")
        || url.len() > 224
    {
        return None;
    }
    let mut after = rest.trim_start();
    if !after.starts_with("<img ") {
        return None;
    }
    let image = crate::discussions::next_tag(&mut after)?;
    let src = image.attr("src")?;
    if src.len() > 224 || hidden(image.opening()) {
        return None;
    }
    let mut thumb = None;
    let mut preview = false;
    for class in image.attr("class")?.split_ascii_whitespace() {
        match class {
            "sharedFilePreviewImage" => preview = true,
            "sizeThumb" | "sizeOriginal" if thumb.is_none() => thumb = Some(class == "sizeThumb"),
            "inline" => (),
            _ => return None,
        }
    }
    let after = after.trim_start().strip_prefix("</a>")?;
    let url = picture(url)?;
    if !preview || picture(src)? != url || crate::profile::showcases::media_source(&url).is_none() {
        return None;
    }
    Some((
        Paragraph::Illustration { url, thumb: thumb? },
        rest.len() - after.len(),
    ))
}

// Keep trusted byte positions separate from prose. An encoded
// example, a comment or a literal U+FFFC cannot create an illustration.
pub(crate) fn illustrations(raw: &str) -> (String, HashMap<usize, Paragraph>) {
    let mut images = HashMap::new();
    let mut text = String::new();
    let mut scan = raw;
    let mut start = 0;
    while let Some(anchor) = crate::discussions::next_tag(&mut scan) {
        if !anchor.opening().starts_with("<a ") {
            continue;
        }
        let Some((image, consumed)) = illustration(&anchor, scan) else {
            continue;
        };
        let end = raw.len() - scan.len() - anchor.opening().len();
        text.push_str(&raw[start..end]);
        images.insert(text.len(), image);
        text.push('\u{fffc}');
        scan = &scan[consumed..];
        start = raw.len() - scan.len();
        if images.len() == 128 {
            break;
        }
    }
    text.push_str(&raw[start..]);
    (text, images)
}

pub(crate) fn line(raw: &str, limit: usize) -> Option<String> {
    let pieces = article_data::paragraphs(raw).ok()?;
    let mut text = pieces
        .iter()
        .map(|p| match p {
            Paragraph::Text(s) | Paragraph::Heading(s) | Paragraph::Bullet(s) => s.as_str(),
            Paragraph::Illustration { .. } => "",
        })
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = text.char_indices();
    if let Some((index, _)) = chars.nth(limit - 1) {
        if chars.next().is_some() {
            text.truncate(index);
            text.push('…');
        }
    }
    Some(text)
}

fn card(open: &str, html: &str, app: u32) -> Option<Guide> {
    let id: u64 = attr(open, "data-publishedfileid")?.parse().ok()?;
    if id == 0
        || attr(open, "data-appid")?.parse::<u32>().ok()? != app
        || attr(open, "href")?
            != format!("https://steamcommunity.com/sharedfiles/filedetails/?id={id}")
        || !elements(html, "div", "workshopItemApp").any(|(t, _)| has(t, "guide"))
    {
        return None;
    }
    let (_, title) = elements(html, "div", "workshopItemTitle").next()?;
    let image = visible(html, "img", "workshopItemPreviewImage")
        .next()
        .and_then(|(t, _)| picture(attr(t, "src")?));
    Some(Guide {
        id,
        title: line(title, 220)?,
        author: elements(html, "span", "workshopItemAuthorName")
            .next()
            .and_then(|(_, s)| line(s, 72))
            .unwrap_or_default(),
        image,
        summary: elements(html, "div", "workshopItemShortDesc")
            .next()
            .and_then(|(_, s)| line(s, 420))
            .unwrap_or_default(),
    })
}

fn listing(html: &str, app: u32, page: usize) -> Result<Batch, &'static str> {
    check_app(html, app)?;
    if elements(html, "span", "page_current")
        .next()
        .is_some_and(|(_, s)| s.trim().parse::<usize>().ok() != Some(page))
    {
        return Err(UNAVAILABLE);
    }
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let mut had_cards = false;
    for (open, body) in visible(html, "a", "workshopItemCollection").take(60) {
        had_cards = true;
        if let Some(guide) = card(open, body, app) {
            if seen.insert(guide.id) {
                rows.push(guide);
            }
        }
    }
    if rows.is_empty() && (had_cards || !html.contains("var paramsGET = ")) {
        return Err(UNAVAILABLE);
    }
    let more = !rows.is_empty()
        && elements(html, "a", "pagelink")
            .any(|(_, s)| s.trim().parse::<usize>().is_ok_and(|n| n > page));
    Ok(Batch { rows, more })
}

fn sections(html: &str, app: u32, id: u64) -> Result<Vec<Paragraph>, &'static str> {
    check_app(html, app)?;
    if elements(html, "div", "bannedNotification").any(|(t, _)| {
        !matches!(
            attr(t, "style")
                .unwrap_or_default()
                .trim()
                .trim_end_matches(';'),
            "display: none" | "display:none"
        )
    }) {
        return Err(UNAVAILABLE);
    }
    let expected = format!("var publishedfileid = '{id}';");
    let file = html
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("var publishedfileid = "));
    if file != Some(expected.as_str()) {
        return Err(INVALID);
    }
    // The full guide template repeats the app ID on its content container.
    // Reject a disagreement with the app navigation, even for a valid file ID.
    let mut remaining = html;
    while let Some((_, open)) = tag(&mut remaining) {
        if attr(open, "id") == Some("sharedfiles_content_ctn") {
            if attr(open, "data-miniprofile-appid")
                .is_some_and(|s| s.parse::<u32>().ok() != Some(app))
            {
                return Err(INVALID);
            }
            break;
        }
    }
    let (_, guide) = visible(html, "div", "guide")
        .find(|(t, _)| has(t, "subSections"))
        .ok_or(NO_TEXT)?;
    let mut markup = String::new();
    if let Some((_, intro)) = visible(html, "div", "guideTopDescription").next() {
        markup.push_str("<p>");
        markup.push_str(intro);
        markup.push_str("</p>");
        if markup.len() > TEXT_LIMIT {
            return Err(TOO_LARGE);
        }
    }
    for (_, section) in visible(guide, "div", "subSection") {
        let Some((_, desc)) = visible(section, "div", "subSectionDesc").next() else {
            continue;
        };
        if let Some((_, heading)) = visible(section, "div", "subSectionTitle").next() {
            markup.push_str("<h2>");
            markup.push_str(heading);
            markup.push_str("</h2>");
        }
        markup.push_str("<p>");
        markup.push_str(desc);
        markup.push_str("</p>");
        if markup.len() > TEXT_LIMIT {
            return Err(TOO_LARGE);
        }
    }
    let rows = article_data::guide_paragraphs(&markup).map_err(|_| NO_TEXT)?;
    if rows.iter().all(|p| matches!(p, Paragraph::Heading(_))) {
        return Err(NO_TEXT);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = r#"<a href="https://steamcommunity.com/app/730/guides/" class="apphub_sectionTab active "><span>Руководства</span></a>"#;
    const CARD: &str = r#"
        <a class="workshopItemCollection ugc" href="https://steamcommunity.com/sharedfiles/filedetails/?id=123" data-appid="730" data-publishedfileid="123">
            <img class="workshopItemPreviewImage" src="https://images.steamusercontent.com/ugc/9/0123456789ABCDEF0123456789ABCDEF01234567/?imw=200">
            <div class="workshopItemApp guide"></div>
            <div class="workshopItemTitle">Карта &amp; тактика</div>
            <span class="workshopItemAuthorName">Автор</span>
            <div class="workshopItemShortDesc"><b>Разбор</b> <span>игры</span><script>hidden</script></div>
        </a>"#;
    const GUIDE: &str = r#"<script>
        var publishedfileid = '123';
        </script>
        <div id="sharedfiles_content_ctn" data-miniprofile-appid="730">
          <div class="guide subSections">
            <div class="subSection detailBox" id="1">
              <div class="subSectionTitle">Маршрут</div>
              <div class="subSectionDesc">Старт<br><div class="bb_code">Финиш</div><img src="https://example.test/a"></div>
            </div>
            <div class="subSection detailBox" id="2">
              <div class="subSectionTitle">Советы</div>
              <div class="subSectionDesc"><ul><li>Пункт</li></ul><iframe src="https://example.test">скрыто</iframe></div>
            </div>
          </div>
          <div class="subSectionDesc">Вне руководства</div>
        </div>"#;

    const ILLUSTRATION: &str = r#"<a class="modalContentLink" href="https://images.steamusercontent.com/ugc/9/0123456789ABCDEF0123456789ABCDEF01234567/" data-modal-content-popup-url="https://example.invalid">
        <img class="sharedFilePreviewImage sizeThumb inline" src="https://images.steamusercontent.com/ugc/9/0123456789ABCDEF0123456789ABCDEF01234567/" alt="" title="">
    </a>"#;

    #[test]
    fn guide_illustrations_are_ordered_and_require_a_matching_raw_pair() {
        let large = ILLUSTRATION.replace("sizeThumb", "sizeOriginal");
        let body = format!("До &amp; после{ILLUSTRATION}Середина{large}Конец");
        let page = format!("{APP}{}", GUIDE.replace("Старт", &body));
        let rows = sections(&page, 730, 123).unwrap();
        assert!(matches!(&rows[..6], [
            Paragraph::Heading(_), Paragraph::Text(before), Paragraph::Illustration { url, thumb: true },
            Paragraph::Text(mid), Paragraph::Illustration { url: other, thumb: false }, Paragraph::Text(end)
        ] if before == "До & после" && mid == "Середина" && end == "Конец" && url == other && picture(url).as_ref() == Some(url)));
        assert!(article_data::paragraphs(&body)
            .unwrap()
            .iter()
            .all(|p| !matches!(p, Paragraph::Illustration { .. })));
        let too_long = format!(
            r#"<div class="guideTopDescription">{}</div>{page}"#,
            "x".repeat(TEXT_LIMIT)
        );
        assert_eq!(sections(&too_long, 730, 123).unwrap_err(), TOO_LARGE);
    }

    #[test]
    fn examples_hidden_images_and_forged_urls_never_become_illustrations() {
        for invalid in [
            ILLUSTRATION.replace('<', "&lt;").replace('>', "&gt;"),
            ILLUSTRATION.replacen("<img", "&lt;img", 1),
            ILLUSTRATION.replace("images.steamusercontent.com", "example.invalid"),
            ILLUSTRATION.replacen("/ugc/9/", "/ugc/8/", 1),
            ILLUSTRATION.replace("sizeThumb", "sizeThumb sizeOriginal"),
            ILLUSTRATION.replace("sizeThumb", "sizeThumb spoiler"),
            ILLUSTRATION.replace("<a ", "<a hidden "),
            ILLUSTRATION.replace("<img ", "<img hidden='false' "),
            ILLUSTRATION.replace("<a ", "<a style='width:20px; DISPLAY : None !important;' "),
            ILLUSTRATION.replace("<img ", "<img style='display:none' "),
            format!("<div hidden><div>{ILLUSTRATION}</div></div>"),
            format!("<div style='display: none'>{ILLUSTRATION}</div>"),
            format!("<span aria-hidden='true'>{ILLUSTRATION}</span>"),
            format!("<script>{ILLUSTRATION}</script>"),
            format!("<!-- {ILLUSTRATION} -->"),
            format!("<span class='bb_spoiler'><span>{ILLUSTRATION}</span></span>"),
            format!("<span class='bb_spoiler'>&lt;/span&gt;{ILLUSTRATION}</span>"),
            format!("[spoiler]{ILLUSTRATION}[/spoiler]"),
            format!("[code]{ILLUSTRATION}[/code]"),
            format!("[code]&#91;/code]{ILLUSTRATION}[/code]"),
            format!("<div class='bb_code'><div class='bb_spoiler'></div>{ILLUSTRATION}</div>"),
            format!("[noparse]{ILLUSTRATION}[/noparse]"),
            format!("<div class='bb_code'><div>{ILLUSTRATION}</div></div>"),
            format!("<pre>{ILLUSTRATION}</pre>"),
            format!("<iframe>{ILLUSTRATION}</iframe>"),
        ] {
            let rows = article_data::guide_paragraphs(&format!(
                "Текст{invalid}&#65532;{ILLUSTRATION}Финал"
            ))
            .unwrap();
            assert_eq!(
                rows.iter()
                    .filter(|p| matches!(p, Paragraph::Illustration { .. }))
                    .count(),
                1
            );
            assert!(matches!(rows.last(), Some(Paragraph::Text(t)) if t == "Финал"));
        }
    }

    #[test]
    fn hidden_section_wrappers_are_checked_before_extracting_markup() {
        let visible = ILLUSTRATION.replace(
            "<img ",
            "<img style='display:inline' data-label='hidden display:none' ",
        );
        let page = format!(
            "{APP}{}",
            GUIDE.replace("Старт", &format!("Старт{visible}"))
        );
        let count = |html: &str| {
            sections(html, 730, 123)
                .unwrap()
                .iter()
                .filter(|p| matches!(p, Paragraph::Illustration { .. }))
                .count()
        };
        assert_eq!(count(&page), 1);
        let tooltip = page.replacen(
            r#"class="subSectionDesc""#,
            r#"title="Советы<br>по игре" class="subSectionDesc""#,
            1,
        );
        assert_eq!(count(&tooltip), 1);
        for suppressed in [
            page.replacen(
                r#"class="subSectionDesc""#,
                r#"class="subSectionDesc" title="Советы<br>по игре" hidden"#,
                1,
            ),
            page.replacen("subSectionDesc", "subSectionDesc bb_spoiler", 1),
            page.replacen(
                "subSection detailBox",
                "subSection detailBox has_adult_content",
                1,
            ),
            page.replacen(
                r#"class="subSectionDesc""#,
                r#"class="subSectionDesc" hidden"#,
                1,
            ),
            page.replacen(
                r#"class="subSection detailBox""#,
                r#"class="subSection detailBox" style="display:none""#,
                1,
            ),
            page.replace("Старт", "<div hidden>Старт")
                .replace("<br>", "</div><br>"),
        ] {
            assert_eq!(count(&suppressed), 0);
        }
        assert_eq!(
            sections(
                &page.replace("guide subSections", "guide subSections bb_spoiler"),
                730,
                123
            )
            .unwrap_err(),
            NO_TEXT
        );
        let intro =
            format!("<div class='guideTopDescription' style='display:none'>{visible}</div>{page}");
        assert_eq!(count(&intro), 1);
    }

    #[test]
    fn late_illustrations_follow_long_steam_tables_and_walkthroughs() {
        // The first illustration in the two public guide layouts appeared
        // only after hundreds of short lines, beyond the normal row budget.
        for (sections_before, lines, pictures) in [(16, 1070, 1), (9, 627, 13)] {
            let cell = if pictures == 1 {
                r#"<div class="bb_table_tr"><div class="bb_table_td">Ячейка</div></div>"#
            } else {
                "Ячейка<br>"
            };
            let mut content = String::new();
            for i in 0..sections_before {
                content.push_str("<h2>Раздел</h2>");
                content
                    .push_str(&cell.repeat(
                        lines / sections_before + usize::from(i < lines % sections_before),
                    ));
            }
            content.push_str("<h2>Иллюстрации</h2><ul><li>Пункт</li></ul>");
            content.push_str(&format!("<span class='bb_spoiler'>{ILLUSTRATION}</span>"));
            content.push_str(&format!("Пример{ILLUSTRATION}").repeat(pictures));
            content.push_str("Финал");
            let page = format!("{APP}{}", GUIDE.replace("Старт", &content));
            let rows = sections(&page, 730, 123).unwrap();
            assert_eq!(
                rows.iter()
                    .filter(|row| matches!(row, Paragraph::Illustration { .. }))
                    .count(),
                pictures
            );
            let before = rows
                .iter()
                .take_while(|row| !matches!(row, Paragraph::Illustration { .. }))
                .filter_map(|row| {
                    if let Paragraph::Text(s) = row {
                        Some(s.as_str())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(before.lines().filter(|s| *s == "Ячейка").count(), lines);
            assert!(before.contains("• Пункт"));
            assert!(rows
                .iter()
                .any(|row| matches!(row, Paragraph::Text(s) if s.contains("Финал"))));
        }
    }

    #[test]
    fn image_flood_keeps_the_rest_of_the_text() {
        let text = format!("Начало{}Конец", ILLUSTRATION.repeat(160));
        let rows = article_data::guide_paragraphs(&text).unwrap();
        assert_eq!(
            rows.iter()
                .filter(|p| matches!(p, Paragraph::Illustration { .. }))
                .count(),
            32
        );
        assert!(matches!(rows.last(), Some(Paragraph::Text(t)) if t == "Конец"));
    }

    #[test]
    fn only_a_matching_public_guide_can_resolve_a_missing_showcase_game() {
        let html = format!("{APP}{GUIDE}");
        assert_eq!(profile_sections(&html, 0, 123).unwrap().0, 730);
        let notice = r#"<div class="bannedNotification">Недоступно</div>"#;
        assert!(profile_sections(&format!("{notice}{html}"), 0, 123).is_err());
        assert!(profile_sections(
            &format!(r#"<div class="bannedNotification" style="display: none;"></div>{html}"#),
            0,
            123
        )
        .is_ok());
        assert!(profile_sections(&html, 10, 123).is_err());
        assert!(profile_sections(&html, 0, 456).is_err());
        assert!(profile_sections(
            &html.replace("steamcommunity.com/app", "elsewhere.example/app"),
            0,
            123
        )
        .is_err());
        assert!(profile_sections(&html.replace("/guides/", "/workshop/"), 0, 123).is_err());
    }

    #[test]
    fn addresses_are_numeric_and_page_starts_at_zero() {
        let path = list_path(730, 0, Language::Russian, Sort::Popular).unwrap();
        assert_eq!(path, "/app/730/guides/?browsefilter=trend&browsesort=trend&p=1&requiredtags%5B0%5D=russian&l=russian");
        let all = list_path(730, 1, Language::All, Sort::Recent).unwrap();
        assert_eq!(
            all,
            "/app/730/guides/?browsefilter=mostrecent&browsesort=mostrecent&p=2&l=russian"
        );
        assert!(list_path(0, 0, Language::All, Sort::Popular).is_err());
        assert!(list_path(730, usize::MAX, Language::All, Sort::Popular).is_err());
        assert!(read(730, 0).is_err());
    }

    #[test]
    fn identifies_cards_and_paging_without_using_supplied_destination() {
        let first = format!(
            r#"{APP}<span class="page_current">1</span>
            <a class="pagelink" href="https://example.test">2</a>{CARD}{CARD}"#
        );
        let batch = listing(&first, 730, 1).unwrap();
        assert!(batch.more);
        assert_eq!(batch.rows.len(), 1);
        let g = &batch.rows[0];
        assert_eq!(g.id, 123);
        assert_eq!(g.title, "Карта & тактика");
        assert_eq!(g.author, "Автор");
        assert_eq!(g.summary, "Разбор игры");
        assert_eq!(g.image.as_deref(),Some("https://images.steamusercontent.com/ugc/9/0123456789ABCDEF0123456789ABCDEF01234567/"));
        assert!(listing(&first, 730, 2).is_err());
        let last =
            format!(r#"{APP}<span class="page_current">2</span><a class='pagelink'>1</a>{CARD}"#);
        assert!(!listing(&last, 730, 2).unwrap().more);
    }

    #[test]
    fn game_listing_excludes_adult_cards_and_hidden_covers() {
        let blocked = CARD.replace(
            "workshopItemCollection ugc",
            "workshopItemCollection ugc has_adult_content",
        );
        let normal = CARD
            .replace(
                "workshopItemCollection ugc",
                "workshopItemCollection ugc ugc_show_warning_image",
            )
            .replace("123", "124");
        let found = listing(&format!("{APP}{blocked}{normal}"), 730, 1).unwrap();
        assert_eq!(found.rows.len(), 1);
        assert_eq!(found.rows[0].id, 124);
        assert!(found.rows[0].image.is_some());
        let no_cover = CARD.replace("<img ", "<img style='display:none' ");
        assert!(
            listing(&format!("{APP}{no_cover}"), 730, 1).unwrap().rows[0]
                .image
                .is_none()
        );
    }

    #[test]
    fn ignores_cross_app_cards_and_untrusted_thumbnails() {
        let poison = CARD.replace("steamcommunity.com/sharedfiles", "other.test/sharedfiles");
        let other = CARD.replace("data-appid=\"730\"", "data-appid=\"440\"");
        let image = CARD.replace(
            "images.steamusercontent.com/",
            "images.steamusercontent.com@other.test/",
        );
        let feed = format!("{APP}{poison}{other}{image}");
        let result = listing(&feed, 730, 1).unwrap();
        assert_eq!(result.rows.len(), 1);
        assert!(result.rows[0].image.is_none());
        assert!(listing(&feed, 440, 1).is_err());
        assert!(listing(&format!("{APP}{other}{poison}"), 730, 1).is_err());
        for path in [
            "9/../",
            "0/0123456789ABCDEF0123456789ABCDEF01234567/",
            "99/00/",
            "9/0123456789ABCDEF0123456789ABCDEF01234567/evil/",
        ] {
            assert!(picture(&format!("https://images.steamusercontent.com/ugc/{path}")).is_none());
        }
    }

    #[test]
    fn nested_sections_exclude_comments_and_check_app_and_file() {
        let page = format!("{APP}{GUIDE}");
        let rows = sections(&page, 730, 123).unwrap();
        assert!(
            matches!(rows.as_slice(), [Paragraph::Heading(a),Paragraph::Text(b),Paragraph::Text(c),
            Paragraph::Heading(d),Paragraph::Bullet(e)] if a=="Маршрут" && b=="Старт" && c=="Финиш" && d=="Советы" && e=="Пункт")
        );
        assert!(sections(&page, 440, 123).is_err());
        assert!(sections(&page, 730, 124).is_err());
        let crossed = page.replace(
            "data-miniprofile-appid=\"730\"",
            "data-miniprofile-appid=\"440\"",
        );
        assert_eq!(sections(&crossed, 730, 123).unwrap_err(), INVALID);
        let intro = format!("<div class='guideTopDescription'>Введение</div>{page}");
        assert!(
            matches!(sections(&intro, 730, 123).unwrap().first(), Some(Paragraph::Text(t)) if t=="Введение")
        );
        let restricted = "const flags = V_GetCookie( 'wants_mature_content_apps' );";
        assert_eq!(listing(restricted, 730, 1).unwrap_err(), RESTRICTED);
        assert_eq!(sections(restricted, 730, 123).unwrap_err(), RESTRICTED);
    }

    #[test]
    #[ignore = "explicit read-only Steam Community guide checks without sign-in"]
    fn live_guides() {
        for app in [730, 367520, 1091500] {
            let first = match list(app, 0, Language::Russian, Sort::Popular) {
                Err(RESTRICTED) if app == 1091500 => continue,
                result => result.expect("public Steam guide list"),
            };
            assert!(!first.rows.is_empty() && first.more);
            assert!(first
                .rows
                .iter()
                .all(|row| row.id != 0 && !row.title.is_empty()));
            assert!(
                first
                    .rows
                    .iter()
                    .take(3)
                    .any(|g| read(app, g.id).is_ok_and(|rows| !rows.is_empty())),
                "no readable public guide among the first three for app {app}"
            );
        }
        let page = list(730, 1, Language::All, Sort::Recent).expect("recent page two");
        assert!(!page.rows.is_empty());
    }
}
