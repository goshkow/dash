//! Public store notices only. No account cookies, responses to publishers or redirects.
use crate::{
    article_data::{decoded, Paragraph},
    native,
};
use keyvalues_parser::{Obj, Value as Field};
use serde_json::{json, Value};

const STORE: &str = "store.steampowered.com";
const UNAVAILABLE: &str = "Не удалось проверить соглашения игры в Steam.";
const INCOMPLETE: &str = "Не удалось получить полный текст соглашения из Steam.";
const LIMIT: usize = 2 * 1024 * 1024;
const MAX_DOCUMENTS: usize = 16;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Debug)]
pub(super) struct Document {
    pub title: String,
    pub url: String,
    pub paragraphs: Vec<Paragraph>,
}

fn get(host: &str, path: &str) -> Option<String> {
    let bytes = native::fetch_progress(host, path, false, Some(LIMIT + 1), |_| {})?;
    if bytes.len() > LIMIT {
        return None;
    }
    String::from_utf8(bytes).ok()
}

pub(super) fn load(app: u32, country_code: &str) -> Result<Vec<Document>> {
    let cc = if country_code.is_empty() {
        "US"
    } else {
        country_code
    };
    if app == 0 || cc.len() != 2 || !cc.bytes().all(|c| c.is_ascii_alphabetic()) {
        return Err(UNAVAILABLE);
    }
    // StoreBrowse lists the actual documents, including noncontiguous indices.
    // /eula/{appid}/ alone returns an HTTP 200 error page even for games with an EULA.
    let input = json!({
        "ids": [{"appid": app}],
        "context": {"language": "russian", "country_code": cc.to_ascii_uppercase()},
        "data_request": {"include_extra_details": true}
    });
    let query =
        url::form_urlencoded::byte_serialize(input.to_string().as_bytes()).collect::<String>();
    let path = format!("/IStoreBrowseService/GetItems/v1/?input_json={query}");
    let response = get("api.steampowered.com", &path)
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or(Value::Null);
    documents(
        app,
        &response,
        || crate::install::public_game_info(app),
        |path| get(STORE, path),
    )
}

struct Notice {
    title: String,
    path: String,
}

fn notice(app: u32, title: &str, link: &str) -> Result<Notice> {
    let title = title.trim();
    if title.is_empty() || title.contains(['<', '>']) || title.contains(char::is_control) {
        return Err(INCOMPLETE);
    }
    Ok(Notice {
        title: title.into(),
        path: document_path(app, link).ok_or(INCOMPLETE)?,
    })
}

// Steam keys are case insensitive. Reject duplicates instead of taking the first.
fn one<'a>(node: &'a Obj<'_>, name: &str) -> Result<Option<&'a Field<'a>>> {
    let mut fields = node
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .flat_map(|(_, fields)| fields.iter());
    let first = fields.next();
    if fields.next().is_some() {
        return Err(UNAVAILABLE);
    }
    Ok(first)
}

fn field<'a>(node: &'a Obj<'_>, name: &str) -> Result<&'a str> {
    one(node, name)?.and_then(Field::get_str).ok_or(INCOMPLETE)
}

fn pics_notices(app: u32, info: &[u8]) -> Result<Vec<Notice>> {
    let raw = std::str::from_utf8(info)
        .map_err(|_| UNAVAILABLE)?
        .trim_end_matches('\0')
        .trim_start_matches('\u{feff}');
    let kv = keyvalues_parser::parse(raw).map_err(|_| UNAVAILABLE)?;
    if !kv.key.eq_ignore_ascii_case("appinfo") || !kv.bases.is_empty() {
        return Err(UNAVAILABLE);
    }
    let root = kv.value.get_obj().ok_or(UNAVAILABLE)?;
    if let Some(id) = one(root, "appid")? {
        if id.get_str() != Some(app.to_string().as_str()) {
            return Err(UNAVAILABLE);
        }
    }
    let common = one(root, "common")?
        .and_then(Field::get_obj)
        .ok_or(UNAVAILABLE)?;
    if field(common, "name")
        .map_err(|_| UNAVAILABLE)?
        .trim()
        .is_empty()
    {
        return Err(UNAVAILABLE);
    }
    let Some(eulas) = one(common, "eulas")? else {
        return Ok(Vec::new());
    };
    let entries = eulas
        .get_obj()
        .filter(|v| !v.is_empty() && v.len() <= MAX_DOCUMENTS)
        .ok_or(INCOMPLETE)?;
    let mut notices = Vec::new();
    for (index, values) in entries.iter() {
        let n = index.parse::<u32>().map_err(|_| INCOMPLETE)?;
        let [value] = values.as_slice() else {
            return Err(INCOMPLETE);
        };
        let entry = value.get_obj().ok_or(INCOMPLETE)?;
        let url = field(entry, "url")?;
        // The list index is unrelated to the suffix, e.g. Apex lists _1 at index 0.
        if n.to_string() != index.as_ref() || url.rsplit('/').next() != Some(field(entry, "id")?) {
            return Err(INCOMPLETE);
        }
        notices.push((n, notice(app, field(entry, "name")?, url)?));
    }
    notices.sort_unstable_by_key(|(index, _)| *index);
    Ok(notices.into_iter().map(|(_, item)| item).collect())
}

fn notices(
    app: u32,
    response: &Value,
    pics: impl FnOnce() -> Option<Vec<u8>>,
) -> Result<Vec<Notice>> {
    let items = response["response"]["store_items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if let [item] = items {
        if item["success"] == 1
            && item["visible"] == true
            && item["item_type"] == 0
            && item["appid"] == app
            && item["id"] == app
            && item["extra_details"].is_object()
        {
            // Steam omits empty repeated protobuf fields.
            let Some(entries) = item["extra_details"].get("eula") else {
                return Ok(Vec::new());
            };
            return entries
                .as_array()
                .filter(|v| v.len() <= MAX_DOCUMENTS)
                .ok_or(INCOMPLETE)?
                .iter()
                .map(|entry| {
                    notice(
                        app,
                        entry["name"].as_str().ok_or(INCOMPLETE)?,
                        entry["url"].as_str().ok_or(INCOMPLETE)?,
                    )
                })
                .collect();
        }
    }
    // PICS can describe a delisted game, but cannot rescind an observed EULA.
    if items
        .iter()
        .any(|item| item["extra_details"].get("eula").is_some())
    {
        return Err(INCOMPLETE);
    }
    pics_notices(app, &pics().ok_or(UNAVAILABLE)?)
}

fn documents(
    app: u32,
    response: &Value,
    pics: impl FnOnce() -> Option<Vec<u8>>,
    fetch: impl Fn(&str) -> Option<String>,
) -> Result<Vec<Document>> {
    let mut docs = Vec::<Document>::new();
    let mut remaining = LIMIT;
    for Notice { title, path } in notices(app, response, pics)? {
        let url = format!("https://{STORE}{path}");
        if docs.iter().any(|d| d.url == url) {
            return Err(INCOMPLETE);
        }
        let html = fetch(&path).ok_or(INCOMPLETE)?;
        remaining = remaining.checked_sub(html.len()).ok_or(INCOMPLETE)?;
        docs.push(Document {
            title,
            url,
            paragraphs: parse(&html)?,
        });
    }
    Ok(docs)
}

fn document_path(app: u32, link: &str) -> Option<String> {
    // Old Steam listings also use http: or a double slash. Rebuild an HTTPS
    // path from the verified numeric ID. Never fetch the URL from a listing.
    let path = link
        .strip_prefix("https://")
        .or_else(|| link.strip_prefix("http://"))?
        .strip_prefix(STORE)?;
    let key = path
        .strip_prefix("/eula/")
        .or_else(|| path.strip_prefix("//eula/"))?;
    let suffix = key.strip_prefix(&format!("{app}_eula_"))?;
    if suffix.parse::<u32>().ok()?.to_string() != suffix {
        return None;
    }
    Some(format!("/eula/{key}?l=russian"))
}

fn parse(html: &str) -> Result<Vec<Paragraph>> {
    // Require Steam's complete document frame, including the language selector.
    // The localized "error loading EULA" placeholder has an eula_content too.
    if !html.trim_end().ends_with("</html>") || html.matches(r#"id="eula_content""#).count() != 1 {
        return Err(INCOMPLETE);
    }
    let (page, main) = html
        .split_once(r#"<div id="eula_main""#)
        .ok_or(INCOMPLETE)?;
    if !page.trim_end().ends_with(r#"<div id="main">"#) {
        return Err(INCOMPLETE);
    }
    let main = main.trim_start().strip_prefix('>').ok_or(INCOMPLETE)?;
    let (header, content) = main
        .split_once(r#"<div class="block_content block_content_inner" id="eula_content">"#)
        .ok_or(INCOMPLETE)?;
    if !header
        .trim_start()
        .starts_with(r#"<table id="eula_language_select">"#)
        || !header
            .split_once("</table>")
            .is_some_and(|(_, rest)| rest.trim() == r#"<div class="block">"#)
    {
        return Err(INCOMPLETE);
    }
    let (body, footer) = content
        .split_once(r#"<br clear="all" />"#)
        .ok_or(INCOMPLETE)?;
    if !footer.trim_start().starts_with("</div>") || !footer.contains("</body>") {
        return Err(INCOMPLETE);
    }
    let body = body
        .trim_end()
        .strip_suffix("</div>")
        .ok_or(INCOMPLETE)?
        .trim_end()
        .strip_suffix("</div>")
        .ok_or(INCOMPLETE)?;
    if body.contains("<!") || body.contains('\u{fffd}') || body.contains("<?") {
        return Err(INCOMPLETE);
    }
    // Steam's rendered BBCode is a small HTML subset. Preserve entity references
    // as text until after XML parsing, so escaped tags can never become markup.
    let xml = format!(
        "<body>{}</body>",
        body.replace('&', "&amp;").replace("<br>", "<br/>")
    );
    let tree = roxmltree::Document::parse_with_options(
        &xml,
        roxmltree::ParsingOptions {
            nodes_limit: 32_000,
            ..Default::default()
        },
    )
    .map_err(|_| INCOMPLETE)?;
    let mut text = Text::default();
    text.visit(tree.root_element(), Paragraph::Text, 0)?;
    text.flush(Paragraph::Text);
    if text.rows.is_empty() {
        return Err(INCOMPLETE);
    }
    Ok(text.rows)
}

#[derive(Default)]
struct Text {
    line: String,
    rows: Vec<Paragraph>,
}

type Style = fn(String) -> Paragraph;

impl Text {
    fn flush(&mut self, style: Style) {
        let line = self.line.split_whitespace().collect::<Vec<_>>().join(" ");
        self.line.clear();
        if !line.is_empty() {
            self.rows.push(style(line));
        }
    }

    fn visit(&mut self, parent: roxmltree::Node<'_, '_>, style: Style, depth: usize) -> Result<()> {
        if depth > 32 {
            return Err(INCOMPLETE);
        }
        let mut number = 0;
        for node in parent.children() {
            if node.is_text() {
                self.line
                    .push_str(&decoded(node.text().unwrap_or_default()));
                continue;
            }
            // Unknown, hidden or active content invalidates the entire document.
            if !node.is_element()
                || node.tag_name().namespace().is_some()
                || !node.attributes().all(|a| match a.name() {
                    "class" => matches!(
                        a.value(),
                        "bb_h1" | "bb_h2" | "bb_h3" | "bb_link" | "bb_ul" | "bb_ol"
                    ),
                    "href" | "target" | "rel" => node.has_tag_name("a"),
                    _ => false,
                })
            {
                return Err(INCOMPLETE);
            }
            let block: Style = match node.tag_name().name() {
                "br" if !node.has_children() => {
                    self.flush(style);
                    continue;
                }
                "b" | "strong" | "u" | "i" | "em" | "span" => {
                    self.visit(node, style, depth + 1)?;
                    continue;
                }
                "a" => {
                    let href = reference(node.attribute("href").ok_or(INCOMPLETE)?)?;
                    // The BBCode renderer sometimes repeats its malformed URL
                    // as the entire label. Display the mailbox once, as text.
                    if node.first_child() == node.last_child()
                        && node.text().is_some_and(|s| mail_label(s) == Some(href.as_str()))
                    {
                        self.line.push_str(&href);
                        continue;
                    }
                    self.visit(node, style, depth + 1)?;
                    if !self.line.trim_end().ends_with(&href) {
                        self.line.push_str(&format!(" ({href})"));
                    }
                    continue;
                }
                "h1" | "h2" | "h3" => Paragraph::Heading,
                "div"
                    if node
                        .attribute("class")
                        .is_some_and(|s| s.starts_with("bb_h")) =>
                {
                    Paragraph::Heading
                }
                "li" if !parent.has_tag_name("ol") => Paragraph::Bullet,
                "li" | "ul" | "ol" | "p" | "div" => Paragraph::Text,
                _ => return Err(INCOMPLETE),
            };
            self.flush(style);
            if parent.has_tag_name("ol") && node.has_tag_name("li") {
                number += 1;
                self.line.push_str(&format!("{number}. "));
            }
            self.visit(node, block, depth + 1)?;
            self.flush(block);
        }
        Ok(())
    }
}

// Some Steam linkfilters prepend a web scheme to a mailto reference.
// Recognize only a bare mailbox, never an arbitrary URL containing userinfo.
fn mail_label(raw: &str) -> Option<&str> {
    let address = raw.strip_prefix("http://mailto:")
        .or_else(|| raw.strip_prefix("https://mailto:"))?;
    let (name, host) = address.split_once('@')?;
    (!name.is_empty()
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
        && host.split('.').all(|part| !part.is_empty()
            && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')))
        .then_some(address)
}

// Keep publisher references as inert text, including Steam's linkfilter wrappers.
fn reference(raw: &str) -> Result<String> {
    let mut href = decoded(raw);
    if let Some(query) = href.strip_prefix("https://steamcommunity.com/linkfilter/?") {
        href = url::form_urlencoded::parse(query.as_bytes())
            .find(|(k, _)| k == "u")
            .ok_or(INCOMPLETE)?
            .1
            .into_owned();
        if let Some(address) = mail_label(&href) {
            return Ok(address.to_owned());
        }
    }
    if let Some(address) = href.strip_prefix("mailto:") {
        href = address.to_owned();
    } else {
        let url = url::Url::parse(&href).map_err(|_| INCOMPLETE)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(INCOMPLETE);
        }
    }
    if href.is_empty() || href.contains(char::is_control) {
        return Err(INCOMPLETE);
    }
    Ok(href)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(details: Value) -> Value {
        json!({"response":{"store_items":[{"item_type":0,"id":42,"appid":42,
            "success":1,"visible":true,"extra_details":details}]}})
    }

    fn page(body: &str) -> String {
        format!(
            r#"<html><body><div id="main"><div id="eula_main" >
            <table id="eula_language_select"><tr><td>Language</td></tr></table>
            <div class="block">
            <div class="block_content block_content_inner" id="eula_content">{body}</div>
            </div><br clear="all" /></div></div></body></html>"#
        )
    }

    #[test]
    fn only_a_successful_matching_item_can_have_no_agreements() {
        let check = |v: &Value| documents(42, v, || None, |_| panic!("unexpected fetch"));
        assert!(check(&listing(json!({"vetted":true}))).unwrap().is_empty());
        assert!(check(&listing(json!({"eula":[]}))).unwrap().is_empty());
        for data in [
            json!({"response":{}}),
            listing(Value::Null),
            listing(json!({"eula":null})),
            listing(json!({"eula":[{}]})),
        ] {
            assert!(check(&data).is_err());
        }
        for (field, value) in [
            ("success", json!(15)),
            ("visible", json!(false)),
            ("id", json!(43)),
            ("appid", json!(43)),
            ("item_type", json!(1)),
        ] {
            let mut data = listing(json!({"vetted":true}));
            data["response"]["store_items"][0][field] = value;
            assert!(check(&data).is_err());
        }
    }

    #[test]
    fn never_guess_or_follow_another_games_link() {
        for bad in [
            "https://store.steampowered.com/eula/42/",
            "https://store.steampowered.com//eula/420_eula_0",
            "https://store.steampowered.com/eula/42_eula_1?l=english",
            "https://store.steampowered.com/eula/42_eula_1%2fother",
            "https://store.steampowered.com/eula/42_eula_1/../other",
            "https://store.steampowered.com.evil.test/eula/42_eula_0",
            "https://store.steampowered.com@other.test/eula/42_eula_0",
            "steam://run/42",
        ] {
            assert!(document_path(42, bad).is_none());
        }
        let items = listing(json!({"eula":[
            {"name":"First","url":"http://store.steampowered.com/eula/42_eula_1"},
            {"name":"Second","url":"https://store.steampowered.com//eula/42_eula_3"}
        ]}));
        let docs = documents(
            42,
            &items,
            || panic!("unexpected PICS"),
            |path| Some(page(path)),
        )
        .unwrap();
        assert_eq!(docs.len(), 2);
        assert_eq!(
            docs[0].url,
            "https://store.steampowered.com/eula/42_eula_1?l=russian"
        );
        assert_eq!(docs[1].title, "Second");
        assert!(
            matches!(&docs[1].paragraphs[0], Paragraph::Text(s) if s == "/eula/42_eula_3?l=russian")
        );
        assert!(documents(
            42,
            &items,
            || panic!("PICS cannot waive the second EULA"),
            |path| path.contains("_1?").then(|| page("first"))
        )
        .is_err());
    }

    fn info(extra: &str) -> Vec<u8> {
        format!(r#""appinfo" {{ "appid" "42" "common" {{ "name" "Game" {extra} }} }}"#).into_bytes()
    }

    #[test]
    fn a_delisted_game_uses_pics_but_an_observed_agreement_cannot_disappear() {
        let mut hidden = listing(Value::Null);
        hidden["response"]["store_items"][0]["success"] = json!(15);
        let mut raw = info(
            r#""EULAS" {
            "0" { "id" "42_eula_1" "name" "Game agreement" "url" "https://store.steampowered.com//eula/42_eula_1" }
        }"#,
        );
        raw.push(0);
        let docs = documents(
            42,
            &hidden,
            || Some(raw),
            |path| {
                assert_eq!(path, "/eula/42_eula_1?l=russian");
                Some(page("Publisher terms"))
            },
        )
        .unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].title, "Game agreement");
        assert!(notices(42, &Value::Null, || Some(info("")))
            .unwrap()
            .is_empty());
        for response in [listing(json!({"eula":[{}]})), listing(json!({"eula":null}))] {
            assert!(notices(42, &response, || panic!("unexpected PICS")).is_err());
        }
        hidden["response"]["store_items"][0]["extra_details"] = json!({"eula":[{}]});
        assert!(notices(42, &hidden, || panic!("unexpected PICS")).is_err());
    }

    #[test]
    fn pics_rejects_ambiguous_malformed_or_unrelated_notices() {
        for raw in [
            br#""appinfo" { "common" { } }"#.to_vec(),
            br#""appinfo" { "common" { "name" "Game" }"#.to_vec(),
            br#""appinfo" { "appid" "43" "common" { "name" "Game" } }"#.to_vec(),
            info(r#""eulas" {}"#),
            info(r#""eulas" "ignored" "Eulas" {}"#),
            info(r#""eulas" { "0" { "id" "42_eula_0" "name" "Test" } }"#),
            info(
                r#""eulas" { "0" { "id" "42_eula_0" "name" "Test" "url" "https://store.steampowered.com/eula/42_eula_1" } }"#,
            ),
            info(
                r#""eulas" { "0" { "id" "43_eula_0" "name" "Test" "url" "https://store.steampowered.com/eula/43_eula_0" } }"#,
            ),
            info(
                r#""eulas" { "0" { "id" "42_eula_0" "name" "Test" "url" "https://other.test/eula/42_eula_0" } }"#,
            ),
            info(
                r#""eulas" { "0" { "id" "42_eula_0" "name" "Test" "url" "https://store.steampowered.com/eula/42_eula_0" "URL" "other" } }"#,
            ),
        ] {
            assert!(pics_notices(42, &raw).is_err());
        }
    }

    #[test]
    fn fails_closed_on_age_checks_placeholders_hidden_or_truncated_text() {
        let placeholder = page("При загрузке этого соглашения произошла ошибка.")
            .replace("eula_language_select", "not_a_language_selector");
        for html in [
            placeholder,
            "<html><body id=\"agegate\">Check age</body></html>".into(),
            page("Visible<script>bad()</script>"),
            page("Visible<div hidden=\"hidden\">bad</div>"),
            page("Visible<span style=\"display:none\">bad</span>"),
            page("Visible<b>cut"),
            page("Read <a href=\"javascript:alert(1)\">this</a>"),
            page(" "),
            page("cut").replace("</body>", ""),
            page("cut").replace("</html>", ""),
        ] {
            assert!(parse(&html).is_err());
        }
    }

    #[test]
    fn wrapped_mailbox_keeps_the_whole_agreement_without_allowing_url_credentials() {
        let wrapper = "https://steamcommunity.com/linkfilter/?u=http%3A%2F%2Fmailto%3A";
        let body = format!(
            r#"Начало<br><a class="bb_link" href="{wrapper}legal%40example.org" target="_blank" rel=" noopener" >http://mailto:legal@example.org</a><br><a href="{wrapper}support%2Bua%40example.org">Контакты</a><br>Последний пункт."#
        );
        let rows = parse(&page(&body)).unwrap();
        assert_eq!(rows.len(), 4);
        assert!(matches!(&rows[1], Paragraph::Text(s) if s == "legal@example.org"));
        assert!(matches!(&rows[2], Paragraph::Text(s) if s == "Контакты (support+ua@example.org)"));
        assert!(matches!(&rows[3], Paragraph::Text(s) if s == "Последний пункт."));
        for bad in ["missing", "a%40b%40other.org", "a%40b.org%2Fpath", "a%0A%40b.org", "%40b.org"] {
            assert!(reference(&format!("{wrapper}{bad}")).is_err());
        }
        assert!(reference("https://user:pass@example.org").is_err());
        assert!(reference("http://mailto:legal@example.org").is_err());
        assert!(parse(&page(&body.replace("Контакты", "<script>bad()</script>"))).is_err());
    }

    #[test]
    fn preserves_long_text_sections_lists_and_publisher_references() {
        let mut html = r#"<div class="bb_h2">Глава &amp; &#8470; 1</div>
            <ul class="bb_ul"><li>Прочитайте <b>текст</b></li></ul>
            <ol><li>Первый</li><li>Второй</li></ol>
            <a class="bb_link" href="https://steamcommunity.com/linkfilter/?u=https%3A%2F%2Fexample.org%2Fterms">Условия</a><br>"#.to_string();
        html.push_str(&format!("{}<br>", "ю".repeat(300)).repeat(175));
        html.push_str("Последний пункт.");
        let rows = parse(&page(&html)).unwrap();
        assert_eq!(rows.len(), 181);
        assert!(matches!(&rows[0], Paragraph::Heading(s) if s == "Глава & № 1"));
        assert!(matches!(&rows[1], Paragraph::Bullet(s) if s == "Прочитайте текст"));
        assert!(matches!(&rows[3], Paragraph::Text(s) if s == "2. Второй"));
        assert!(
            matches!(&rows[4], Paragraph::Text(s) if s == "Условия (https://example.org/terms)")
        );
        assert!(matches!(&rows[180], Paragraph::Text(s) if s == "Последний пункт."));
    }

    #[test]
    #[ignore = "Read-only anonymous Steam PICS and public EULA pages"]
    fn public_game_eula_pics() {
        for (app, count) in [(252490, 1), (730, 0), (1091500, 1)] {
            let docs = documents(
                app,
                &Value::Null,
                || crate::install::public_game_info(app),
                |path| get(STORE, path),
            )
            .unwrap_or_else(|e| panic!("{app}: {e}"));
            assert_eq!(docs.len(), count, "{app}");
            if app == 252490 {
                assert_eq!(
                    docs[0].url,
                    "https://store.steampowered.com/eula/252490_eula_0?l=russian"
                );
                assert!(!docs[0].paragraphs.is_empty());
            }
        }
    }

    #[test]
    #[ignore = "Read-only public Steam StoreBrowse and localized EULA pages"]
    fn live_eula() {
        for (app, indices) in [
            (730, &[][..]),
            (252490, &[0][..]),
            (1091500, &[0][..]),
            (1172470, &[1][..]),
            (1245620, &[0, 1][..]),
        ] {
            let docs = load(app, "us").unwrap_or_else(|e| panic!("{app}: {e}"));
            assert_eq!(docs.len(), indices.len(), "{app}");
            for (doc, index) in docs.iter().zip(indices) {
                assert_eq!(
                    doc.url,
                    format!("https://{STORE}/eula/{app}_eula_{index}?l=russian")
                );
                assert!(!doc.paragraphs.is_empty());
            }
            if app == 1091500 {
                let rows = &docs[0].paragraphs;
                assert!(rows.len() > 100);
                assert!(rows.iter().any(|row|
                    matches!(row, Paragraph::Text(v) if v.contains("legal@cdprojektred.com") && !v.contains("http://mailto:"))));
                assert!(matches!(rows.last(), Some(Paragraph::Text(v)) if v.contains("юридического отдела")));
            }
            if app == 1245620 {
                assert!(docs[0].paragraphs.len() > 50);
                assert!(docs[0]
                    .paragraphs
                    .iter()
                    .any(|row| matches!(row, Paragraph::Text(v) if v.contains("СОГЛАШЕНИЕ"))));
            }
        }
    }
}
