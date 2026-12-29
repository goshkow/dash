//! Public Steam reviews. Requests use no account cookies, keys or disk cache.
use crate::native;
use serde_json::{json, Value};
use std::collections::HashSet;

pub(crate) mod history;

// Keep "all" at index zero in the UI despite Steam's purchase enum.
const PURCHASE_TYPES: [u8; 3] = [1, 0, 2];
// Inclusive hours at the time of writing. Zero denotes an open end.
const PLAYTIME_HOURS: [(u32, u32); 5] = [(0, 0), (0, 2), (2, 10), (10, 100), (100, 0)];

#[derive(Clone, Copy, PartialEq, Eq, Default, Hash, Debug)]
pub struct Query {
    pub app: u32,
    pub language_all: bool,
    pub recent: bool,
    /// 0 = helpful or recent, 2 = updated, 3 = funny.
    pub extra_sort: u8,
    /// 0 = all, 1 = positive, 2 = negative (Steam EUserReviewsReviewType).
    pub filter: u8,
    /// 0 = all, 1 = Steam, 2 = other.
    pub purchase: u8,
    pub time: u8,
    pub deck: bool,
    /// Inclusive UTC Unix timestamps.
    pub dates: Option<(u32, u32)>,
}

impl Query {
    pub fn for_app(app: u32) -> Self {
        Self {
            app,
            ..Default::default()
        }
    }

    pub fn valid(&self) -> bool {
        self.app != 0
            && self.filter <= 2
            && (self.extra_sort == 0 || (!self.recent && matches!(self.extra_sort, 2 | 3)))
            && usize::from(self.purchase) < PURCHASE_TYPES.len()
            && usize::from(self.time) < PLAYTIME_HOURS.len()
            // Steam treats a zero timestamp as an omitted bound and ignores both.
            && self.dates.is_none_or(|(start, end)| start > 0 && start <= end)
    }

    pub fn sort_id(&self) -> u8 {
        if self.recent {
            1
        } else {
            self.extra_sort
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Review {
    pub id: u64,
    pub author: Option<u64>,
    pub recommended: bool,
    pub text: String,
    pub date: String,
    pub timestamp: u64,
    pub minutes: u64,
    pub helpful: u64,
    pub funny: u64,
    pub gifted: bool,
    pub early: bool,
    pub reply: String,
    pub language: String,
}

impl Review {
    /// Keep a collapsed card small even when a Steam review spans several screens.
    pub(crate) fn excerpt(&self) -> std::borrow::Cow<'_, str> {
        let Some((end, _)) = self.text.char_indices().nth(380) else {
            return self.text.as_str().into();
        };
        let mut brief = self.text[..end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        brief.push('…');
        brief.into()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Batch {
    pub rows: Vec<Review>,
    pub next: Option<String>,
    pub total: Option<u32>,
    /// First-page score totals can include reviews outside the Funny sort.
    pub balance: Option<(u32, u32)>,
}

const PAGE: usize = 20;
const MAX_CHARS: usize = 12_000;

fn valid_cursor(cursor: &str) -> bool {
    !cursor.is_empty() && cursor.len() <= 1024 && cursor.bytes().all(|c| c.is_ascii_graphic())
}

// Steamworks replaced /appreviews/{appid} with this anonymous service.
// https://partner.steamgames.com/doc/webapi/IUserReviewsService
fn path(query: Query, cursor: &str) -> Option<String> {
    if !query.valid() || !valid_cursor(cursor) {
        return None;
    }
    let mut input = json!({
        "appid":query.app, "languages":[if query.language_all { "all" } else { "russian" }],
        "display_language":"russian", "cursor":cursor, "num_per_page":PAGE,
        "filter":query.sort_id(), "day_range":0, "review_type":query.filter,
        "purchase_type":PURCHASE_TYPES[usize::from(query.purchase)]
    });
    let (min, max) = PLAYTIME_HOURS[usize::from(query.time)];
    if min > 0 {
        input["playtime_min_hours"] = json!(min);
    }
    if max > 0 {
        input["playtime_max_hours"] = json!(max);
    }
    if query.deck {
        input["primarily_steam_deck"] = json!(true);
    }
    if let Some((start, end)) = query.dates {
        input["date_range_start"] = json!(start);
        input["date_range_end"] = json!(end);
    }
    let encoded =
        url::form_urlencoded::byte_serialize(input.to_string().as_bytes()).collect::<String>();
    Some(format!(
        "/IUserReviewsService/GetAppReviews/v1/?input_json={encoded}"
    ))
}

pub fn fetch(query: Query, cursor: &str) -> Option<Batch> {
    let bytes = native::fetch("api.steampowered.com", &path(query, cursor)?, false)?;
    let data: Value = serde_json::from_slice(&bytes).ok()?;
    parse(query, cursor, &data["response"])
}

fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn count(value: &Value) -> Option<u32> {
    number(value)?.try_into().ok()
}

fn balance(summary: &Value) -> Option<(u32, u32)> {
    let positive = count(&summary["total_positive"])?;
    let negative = count(&summary["total_negative"])?;
    let sum = positive.checked_add(negative)?;
    if let Some(total) = summary.get("total_reviews") {
        if count(total)? != sum {
            return None;
        }
    }
    Some((positive, negative))
}

fn parse(query: Query, cursor: &str, data: &Value) -> Option<Batch> {
    let total = count(&data["total_matching"]);
    let summary = &data["query_summary"];
    // Steam omits repeated protobuf fields for some empty result sets.
    let entries: &[Value] = match data.get("reviews") {
        Some(entries) => entries.as_array()?,
        None if count(&summary["num_reviews"]) == Some(0) || total == Some(0) => &[],
        None => return None,
    };
    let mut ids = HashSet::new();
    let rows: Vec<_> = entries
        .iter()
        .take(PAGE)
        .filter_map(|row| review(query, row))
        .filter(|row| ids.insert(row.id))
        .collect();
    if rows.is_empty() && !entries.is_empty() {
        return None;
    }
    let next = data["cursor"]
        .as_str()
        .filter(|&token| !rows.is_empty() && token != cursor && token != "*" && valid_cursor(token))
        .map(str::to_owned);
    Some(Batch {
        rows,
        next,
        total,
        balance: balance(summary),
    })
}

pub(crate) fn review(query: Query, row: &Value) -> Option<Review> {
    let id = number(&row["recommendationid"]).filter(|&id| id > 0)?;
    let recommended = row["voted_up"].as_bool()?;
    let language = row["language"].as_str()?;
    if (query.filter == 1 && !recommended)
        || (query.filter == 2 && recommended)
        || (!query.language_all && language != "russian")
        || language.is_empty()
        || language.len() > 32
        || !language
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return None;
    }
    let timestamp =
        number(&row["timestamp_created"]).filter(|&t| (1..=u32::MAX as u64).contains(&t))?;
    let author = &row["author"];
    let at_review = number(&author["playtime_at_review"]);
    if (query.purchase != 0 && row["steam_purchase"].as_bool() != Some(query.purchase == 1))
        || (query.deck && row["primarily_steam_deck"].as_bool() != Some(true))
        || query
            .dates
            .is_some_and(|(start, end)| !(start..=end).contains(&(timestamp as u32)))
    {
        return None;
    }
    if query.time != 0 {
        let &(min, max) = PLAYTIME_HOURS.get(usize::from(query.time))?;
        let minutes = at_review?;
        if minutes < u64::from(min) * 60 || (max != 0 && minutes > u64::from(max) * 60) {
            return None;
        }
    }
    let date = jiff::Timestamp::from_second(timestamp as i64)
        .ok()?
        .to_zoned(jiff::tz::TimeZone::system())
        .strftime("%d.%m.%Y")
        .to_string();
    let text = plain(row["review"].as_str()?);
    if text.is_empty() {
        return None;
    }
    Some(Review {
        id,
        author: number(&author["steamid"]).filter(|&id| dash_cm::is_person(id)),
        recommended,
        text,
        date,
        timestamp,
        minutes: at_review
            .or_else(|| number(&author["playtime_forever"]))
            .unwrap_or_default(),
        helpful: number(&row["votes_up"]).unwrap_or_default(),
        funny: number(&row["votes_funny"]).unwrap_or_default(),
        gifted: row["received_for_free"].as_bool().unwrap_or_default(),
        early: row["written_during_early_access"]
            .as_bool()
            .unwrap_or_default(),
        reply: row["developer_response"]
            .as_str()
            .map(|text| plain_limited(text, 4_000))
            .unwrap_or_default(),
        language: language.into(),
    })
}

fn link(word: &str) -> bool {
    if !word.contains(['.', ':']) {
        return false;
    }
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    let lower = word.to_ascii_lowercase();
    if lower.contains("://") || lower.starts_with("www.") || lower.starts_with("mailto:") {
        return true;
    }
    let host = lower.split(['/', '?', '#', ':']).next().unwrap_or("");
    let Some((name, suffix)) = host.rsplit_once('.') else {
        return false;
    };
    !name.is_empty()
        && ((2..=20).contains(&suffix.len()) && suffix.bytes().all(|c| c.is_ascii_alphabetic())
            || matches!(suffix, "рф" | "рус"))
}

// Render text only. Never fetch linked media. Keep ordinary bracketed content
// (scores, key bindings), line breaks and visible link captions.
fn plain(raw: &str) -> String {
    plain_limited(raw, MAX_CHARS)
}

fn plain_limited(raw: &str, limit: usize) -> String {
    // Bound processing of unusually large or malformed markup before decoding.
    let bound = raw
        .char_indices()
        .nth(4 * limit)
        .map_or(raw.len(), |(n, _)| n);
    let raw = &raw[..bound];
    let source = raw
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&#91;", "[")
        .replace("&#93;", "]");
    let mut input = source.as_str();
    let mut body = String::new();
    let mut hidden = Vec::new();
    while let Some(ch) = input.chars().next() {
        input = &input[ch.len_utf8()..];
        if matches!(ch, '[' | '<') {
            let close = if ch == '[' { b']' } else { b'>' };
            if let Some(end) = input
                .as_bytes()
                .iter()
                .take(2048)
                .position(|&b| b == close || b == ch as u8)
                .filter(|&n| input.as_bytes()[n] == close)
            {
                let tag = input[..end].trim();
                let closing = tag.starts_with('/');
                let name = tag
                    .trim_start_matches('/')
                    .split(['=', ' ', '/', '\t', '\n'])
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let markup = if ch == '<' {
                    tag.as_bytes()
                        .first()
                        .is_some_and(|&c| c.is_ascii_alphabetic() || matches!(c, b'/' | b'!'))
                } else {
                    matches!(
                        name.as_str(),
                        "b" | "i"
                            | "u"
                            | "h1"
                            | "h2"
                            | "h3"
                            | "strike"
                            | "spoiler"
                            | "url"
                            | "img"
                            | "quote"
                            | "code"
                            | "list"
                            | "olist"
                            | "*"
                            | "table"
                            | "tr"
                            | "th"
                            | "td"
                            | "previewyoutube"
                            | "noparse"
                            | "hr"
                            | "br"
                            | "p"
                            | "float"
                            | "color"
                    )
                };
                if markup {
                    input = &input[end + 1..];
                    if closing {
                        if hidden.last() == Some(&name) {
                            hidden.pop();
                        }
                    } else if name == "spoiler"
                        || (matches!(name.as_str(), "span" | "div")
                            && tag.to_ascii_lowercase().contains("spoiler"))
                    {
                        if hidden.is_empty() {
                            body.push_str("[спойлер]");
                        }
                        hidden.push(name);
                        continue;
                    } else if matches!(name.as_str(), "script" | "style")
                        || hidden.last() == Some(&name)
                    {
                        hidden.push(name);
                        continue;
                    }
                    if hidden.is_empty() {
                        match name.as_str() {
                            "br" | "p" | "hr" | "h1" | "h2" | "h3" | "tr" | "li" | "quote" => {
                                body.push('\n')
                            }
                            "*" => body.push_str("\n• "),
                            "td" | "th" | "url" | "img" => body.push(' '),
                            _ => {}
                        }
                    }
                    continue;
                }
            }
        }
        if hidden.is_empty()
            && !matches!(ch, '\u{200b}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        {
            if ch == '\n' || !ch.is_control() {
                body.push(ch);
            } else {
                body.push(' ');
            }
        }
    }

    let mut out = String::new();
    let mut blank = false;
    for line in body.lines() {
        if line.trim().is_empty() {
            blank = true;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank { "\n\n" } else { "\n" });
        }
        blank = false;
        for (i, word) in line.split_whitespace().enumerate() {
            if i != 0 {
                out.push(' ');
            }
            out.push_str(if link(word) { "[ссылка]" } else { word });
        }
    }
    let mut chars = out.char_indices();
    if let Some((at, _)) = chars.nth(limit - 1) {
        if chars.next().is_some() {
            out.truncate(at);
            out.push('…');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query() -> Query {
        Query {
            app: 1091500,
            ..Default::default()
        }
    }

    fn item(id: u64, positive: bool, language: &str) -> Value {
        json!({
            "recommendationid":id.to_string(), "voted_up":positive, "language":language,
            "timestamp_created":1_700_000_000, "review":"Хорошо", "votes_up":"17",
            "author":{"steamid":"76561197960265729", "playtime_at_review":"83", "playtime_forever":180}
        })
    }

    #[test]
    fn serializes_filters_and_opaque_cursor_once() {
        let q = Query {
            language_all: true,
            filter: 2,
            recent: true,
            ..query()
        };
        let cursor = "Ao+W/C=&Q%2F";
        let url = path(q, cursor).unwrap();
        let (_, encoded) = url.split_once('?').unwrap();
        let params: Vec<_> = url::form_urlencoded::parse(encoded.as_bytes()).collect();
        assert_eq!(params.len(), 1);
        let input: Value = serde_json::from_str(&params[0].1).unwrap();
        assert_eq!(input["cursor"], cursor);
        assert_eq!(input["languages"], json!(["all"]));
        assert_eq!(input["filter"], 1);
        assert_eq!(input["purchase_type"], 1);
        assert_eq!(input["review_type"], 2);
        assert!(path(q, "\n").is_none());
        assert!(path(Query::default(), "*").is_none());
        assert!(path(Query { filter: 3, ..q }, "*").is_none());
    }

    #[test]
    fn advanced_filters_use_steam_enums_and_inclusive_hours() {
        fn input(query: Query) -> Value {
            let url = path(query, "*").unwrap();
            let params = url.split_once('?').unwrap().1;
            let (_, json) = url::form_urlencoded::parse(params.as_bytes())
                .next()
                .unwrap();
            serde_json::from_str(&json).unwrap()
        }
        let q = Query {
            extra_sort: 3,
            purchase: 1,
            deck: true,
            dates: Some((100, 100)),
            ..query()
        };
        let params = input(q);
        assert_eq!(params["filter"], 3);
        assert_eq!(params["purchase_type"], 0);
        assert_eq!(params["primarily_steam_deck"], true);
        assert_eq!(params["date_range_start"], 100);
        assert_eq!(params["date_range_end"], 100);
        let other = input(Query {
            extra_sort: 2,
            purchase: 2,
            ..query()
        });
        assert_eq!(other["filter"], 2);
        assert_eq!(other["purchase_type"], 2);
        for field in ["primarily_steam_deck", "date_range_start", "date_range_end"] {
            assert!(other.get(field).is_none());
        }
        for (time, min, max) in [
            (0, None, None),
            (1, None, Some(2)),
            (2, Some(2), Some(10)),
            (3, Some(10), Some(100)),
            (4, Some(100), None),
        ] {
            let params = input(Query { time, ..q });
            assert_eq!(count(&params["playtime_min_hours"]), min);
            assert_eq!(count(&params["playtime_max_hours"]), max);
        }
        for invalid in [
            Query { recent: true, ..q },
            Query { extra_sort: 1, ..q },
            Query { extra_sort: 4, ..q },
            Query { purchase: 3, ..q },
            Query { time: 5, ..q },
            Query {
                dates: Some((0, 100)),
                ..q
            },
            Query {
                dates: Some((101, 100)),
                ..q
            },
        ] {
            assert!(path(invalid, "*").is_none());
        }
    }

    #[test]
    fn score_counts_are_independent_of_matches_and_never_inferred() {
        let data = json!({
            "total_matching":"1", "reviews":[item(1, true, "russian")],
            "query_summary":{"total_positive":"23", "total_negative":7, "total_reviews":30}
        });
        let batch = parse(
            Query {
                extra_sort: 3,
                ..query()
            },
            "*",
            &data,
        )
        .unwrap();
        assert_eq!((batch.total, batch.balance), (Some(1), Some((23, 7))));
        let empty = json!({
            "total_matching":0, "query_summary":{"total_positive":0, "total_negative":0}
        });
        let batch = parse(query(), "*", &empty).unwrap();
        assert_eq!((batch.total, batch.balance), (Some(0), Some((0, 0))));
        for summary in [
            json!({"total_positive":7}),
            json!({"total_negative":7}),
            json!({"total_positive":1, "total_negative":1, "total_reviews":3}),
            json!({"total_positive":u32::MAX, "total_negative":1}),
        ] {
            let data = json!({"reviews":[], "query_summary":summary});
            let batch = parse(query(), "*", &data).unwrap();
            assert_eq!((batch.total, batch.balance), (None, None));
        }
    }

    #[test]
    fn filtered_rows_use_playtime_at_review_and_plain_bounded_replies() {
        let q = Query {
            purchase: 2,
            time: 2,
            deck: true,
            dates: Some((1_700_000_000, 1_700_000_000)),
            ..query()
        };
        let mut row = item(11, true, "russian");
        row["steam_purchase"] = json!(false);
        row["primarily_steam_deck"] = json!(true);
        row["votes_funny"] = json!("31");
        row["received_for_free"] = json!(true);
        row["written_during_early_access"] = json!(true);
        row["developer_response"] =
            json!("[b]Спасибо![/b] [spoiler]тайна[/spoiler] https://example.org");
        assert!(review(q, &row).is_none()); // 83 minutes at review vs. 180 lifetime.
        row["author"]["playtime_at_review"] = json!(120);
        let result = review(q, &row).unwrap();
        assert!(result.gifted && result.early);
        assert_eq!(result.funny, 31);
        assert_eq!(result.reply, "Спасибо! [спойлер] [ссылка]");
        row["author"]["playtime_at_review"] = json!(600);
        row["developer_response"] = json!("я".repeat(4_001));
        let reply = review(q, &row).unwrap().reply;
        assert_eq!(reply.chars().count(), 4_000);
        assert!(reply.ends_with('…'));
        for (field, wrong) in [
            ("timestamp_created", json!(1_700_000_001)),
            ("steam_purchase", json!(true)),
            ("primarily_steam_deck", json!(false)),
        ] {
            let mut other = row.clone();
            other[field] = wrong;
            assert!(review(q, &other).is_none());
        }
    }

    #[test]
    fn mixed_page_ignores_duplicates_malformed_and_wrong_language_rows() {
        let data = json!({"cursor":"abc+/", "reviews":[
            item(100,true,"russian"), item(100,true,"russian"), Value::Null, item(0,true,"russian"),
            item(101,false,"russian"), item(102,true,"english")
        ]});
        let batch = parse(query(), "*", &data).unwrap();
        assert_eq!(batch.rows.len(), 2);
        assert_eq!(batch.next.as_deref(), Some("abc+/"));
        let r = &batch.rows[0];
        assert_eq!(
            (r.id, r.author, r.timestamp, r.minutes, r.helpful),
            (100, Some(76561197960265729), 1_700_000_000, 83, 17)
        );
        assert_eq!(r.date.len(), 10);
        assert!(r.recommended && !batch.rows[1].recommended);
        let q = Query {
            language_all: true,
            filter: 1,
            ..query()
        };
        let batch = parse(q, "abc+/", &data).unwrap();
        assert_eq!(batch.rows.len(), 2);
        assert_eq!(batch.rows[1].language, "english");
        assert!(batch.next.is_none());
        let batch = parse(Query { filter: 2, ..q }, "*", &data).unwrap();
        assert_eq!(batch.rows.len(), 1);
        assert_eq!(batch.rows[0].id, 101);
    }

    #[test]
    fn invalid_author_and_missing_playtime_do_not_remove_a_valid_review() {
        let mut row = item(11, false, "russian");
        row["author"] = json!({"steamid":42, "playtime_forever":77});
        let r = review(query(), &row).unwrap();
        assert!(r.author.is_none());
        assert_eq!(r.minutes, 77);
        row["timestamp_created"] = json!(-10);
        assert!(review(query(), &row).is_none());
        assert!(parse(query(), "*", &json!({})).is_none());
        assert!(parse(query(), "*", &json!({"reviews":[null,{}]})).is_none());
        for data in [
            json!({"reviews":[], "cursor":"abc"}),
            json!({"query_summary":{"num_reviews":0}}),
        ] {
            let b = parse(query(), "*", &data).unwrap();
            assert!(b.rows.is_empty() && b.next.is_none());
        }
    }

    #[test]
    fn preserves_long_text_and_hides_spoilers_links_and_markup() {
        let source = "[h2]Игра[/h2][b]Отлично[/b] [10/10]\r\n\r\nПродолжение: [Spoiler]секрет [spoiler]ещё[/spoiler][/SPOILER].\n\
                      [url=https://bad.test]читать[/url] www.example.org\n\
                      <i>конец</i><script>hidden</script>";
        assert_eq!(
            plain(source),
            "Игра\nОтлично [10/10]\n\nПродолжение: [спойлер].\nчитать [ссылка]\nконец"
        );
        assert_eq!(plain("2 < 3 [spoiler]никаких подсказок"), "2 < 3 [спойлер]");
        assert_eq!(
            plain("&lt;span class='bb_spoiler'&gt;тайна&lt;/span&gt;"),
            "[спойлер]"
        );
        assert_eq!(plain("[url]https://a.test/p[/url] 1.99"), "[ссылка] 1.99");
        let body = "тест. ".repeat(1200);
        assert_eq!(plain(&body), body.trim_end());
        let long = plain(&"☀".repeat(MAX_CHARS + 10));
        assert_eq!(long.chars().count(), MAX_CHARS);
        assert!(long.ends_with('…'));
    }

    #[test]
    #[ignore = "explicit public Steam advanced review checks without signing in"]
    fn public_advanced_reviews() {
        let dates = (1_704_067_200, 1_735_689_599); // calendar year 2024 in UTC
        let q = Query {
            language_all: true,
            extra_sort: 3,
            purchase: 1,
            time: 3,
            deck: true,
            dates: Some(dates),
            ..query()
        };
        let funny = fetch(q, "*").expect("funny reviews by Steam Deck players");
        assert!(funny.rows.len() > 1);
        assert!(funny.total.is_some_and(|n| n as usize >= funny.rows.len()));
        assert!(funny.balance.is_some());
        assert!(funny.rows.windows(2).all(|w| w[0].funny >= w[1].funny));
        assert!(funny.rows.iter().all(|r| (600..=6_000).contains(&r.minutes)
            && (dates.0..=dates.1).contains(&(r.timestamp as u32))));
        let updated = fetch(
            Query {
                extra_sort: 2,
                purchase: 2,
                time: 1,
                deck: false,
                ..q
            },
            "*",
        )
        .expect("updated reviews by authors who purchased elsewhere");
        assert!(!updated.rows.is_empty() && updated.rows.iter().all(|r| r.minutes <= 120));
    }

    #[test]
    #[ignore = "explicit public Steam review checks without signing in"]
    fn live_reviews() {
        let q = Query {
            recent: true,
            filter: 2,
            ..query()
        };
        let first = fetch(q, "*").expect("first page of recent reviews");
        assert!(
            first.rows.len() > 1
                && first
                    .rows
                    .iter()
                    .all(|r| !r.recommended && r.language == "russian")
        );
        let second = fetch(q, first.next.as_deref().expect("next page"))
            .expect("next page of recent reviews");
        assert!(second
            .rows
            .iter()
            .any(|r| !first.rows.iter().any(|p| p.id == r.id)));
        let q = Query {
            language_all: true,
            filter: 1,
            ..query()
        };
        let helpful = fetch(q, "*").expect("helpful reviews");
        assert!(!helpful.rows.is_empty() && helpful.rows.iter().all(|r| r.recommended));
    }
}
