//! Steam's public badge collection and the signed-in owner's separate picker.
use super::{
    community::{self, attr, elements, inner, tags, Badge},
    gallery::{fetch, MAX_PAGE},
    showcases, visible_text,
};
use dash_cm::profile_style::Badge as Favorite;
use serde_json::Value;
use std::collections::HashSet;

const UNAVAILABLE: &str = "Не удалось загрузить значки Steam";
const HIDDEN: &str = "Значки недоступны для просмотра";
const PAGE_SIZE: usize = 150;

#[derive(Default)]
pub(crate) struct Item {
    pub badge: Badge,
    pub favorite_key: Option<Favorite>,
    pub xp: String,
    pub unlocked: String,
}

#[derive(Default)]
pub(crate) struct Page {
    pub items: Vec<Item>,
    pub more: bool,
    pub level: Option<u32>,
    pub xp: String,
    pub remaining: String,
    pub percent: Option<u8>,
}

fn route(owner: u64, xml: &str) -> Result<String, &'static str> {
    let subject = super::identity(owner, xml.as_bytes()).ok_or(UNAVAILABLE)?;
    if subject.private {
        return Err(HIDDEN);
    }
    Ok(subject
        .path
        .as_deref()
        .and_then(|path| path.strip_suffix("/?l=russian"))
        .map_or_else(|| format!("/profiles/{owner}"), str::to_owned))
}

pub(crate) fn load(owner: u64, page: u32) -> Result<Page, &'static str> {
    if !dash_cm::is_person(owner) || !(1..=MAX_PAGE).contains(&page) {
        return Err(UNAVAILABLE);
    }
    let xml = fetch(&format!("/profiles/{owner}/?xml=1"), 384 * 1024)?;
    let path = route(owner, &xml)?;
    let url = format!("{path}/badges/?l=russian&p={page}");
    listing(&fetch(&url, 2 * 1024 * 1024)?, &path, page)
}

// Unlike the public collection, #profile_edit_config identifies the owner's
// actual community items. An app id never identifies an individual item.
fn number(value: &Value) -> Option<u64> {
    match value {
        Value::String(s) if s.bytes().all(|c| c.is_ascii_digit()) => s.parse().ok(),
        _ => value.as_u64(),
    }
}

fn favorite_key(row: &Value) -> Option<Favorite> {
    let item = row.get("communityitemid").map_or(Some(0), number)?;
    let badge = row.get("badgeid").map_or(Some(0), number)?;
    match (item, badge) {
        (0, 0) => None,
        (id, 0) => Some(Favorite::Item(id)),
        (0, id) => Some(Favorite::Community(id.try_into().ok()?)),
        _ => None,
    }
}

fn choice(row: &Value, current: Option<Favorite>) -> Option<Item> {
    let key = favorite_key(row)?;
    let app = match key {
        Favorite::Item(_) => u32::try_from(number(&row["appid"])?)
            .ok()
            .filter(|&n| n > 0)?,
        Favorite::Community(_) if row.get("communityitemid").is_none() => 0,
        Favorite::Community(_) => return None,
    };
    let title = visible_text(row["name"].as_str()?, 128);
    if title.is_empty() {
        return None;
    }
    let image = row["icon"]
        .as_str()
        .and_then(|url| url.split('?').next())
        .and_then(|url| valid_icon(url, app))
        .unwrap_or_default()
        .to_owned();
    let detail = match key {
        Favorite::Community(_) => "Значок сообщества",
        Favorite::Item(_) if number(&row["border_color"]) == Some(1) => "Металлический значок",
        Favorite::Item(_) => "Значок игры",
    };
    Some(Item {
        badge: Badge {
            app,
            title,
            detail: detail.into(),
            image,
            favorite: current == Some(key),
        },
        favorite_key: Some(key),
        xp: number(&row["xp"]).map_or_else(String::new, |xp| format!("{xp} ед. опыта")),
        unlocked: String::new(),
    })
}

// Keep this private response out of the visitor cache, even on the owner's
// own profile. The editor rechecks its session and game filter before use.
pub(crate) fn editable(data: &Value) -> Result<Vec<Item>, &'static str> {
    let rows = match &data["rgBadges"] {
        Value::Array(empty) if empty.is_empty() => return Ok(Vec::new()),
        Value::Object(rows) => rows,
        _ => return Err(UNAVAILABLE),
    };
    let current = favorite_key(&data["FavoriteBadge"]);
    let mut keys = HashSet::new();
    let items = rows
        .values()
        .filter_map(|row| choice(row, current))
        .filter(|item| keys.insert(item.favorite_key))
        .collect::<Vec<_>>();
    if !rows.is_empty() && items.is_empty() {
        return Err(UNAVAILABLE);
    }
    Ok(items)
}

// Standard and foil badges can have the same app id. Never mistake a
// community award's numeric identifier (such as 13) for a Steam game.
fn badge_key(row: &str, profile: &str) -> Option<(u32, u32, bool)> {
    let (link, _) = elements(row, "badge_row_overlay").next()?;
    let suffix = attr(link, "href")
        .strip_prefix(profile)?
        .strip_prefix('/')?;
    let (suffix, foil) = suffix
        .strip_suffix("?border=1")
        .map_or((suffix, false), |s| (s, true));
    let (kind, id) = suffix.trim_end_matches('/').split_once('/')?;
    if !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let id = id.parse::<u32>().ok().filter(|n| *n != 0)?;
    match kind {
        "gamecards" => Some((id, 0, foil)),
        "badges" if !foil => Some((0, id, false)),
        _ => None,
    }
}

fn icon(row: &str, app: u32) -> Option<String> {
    let (tag, _) = elements(row, "badge_icon").next()?;
    // src is usually a transparent pixel until the web page is scrolled.
    let delayed = attr(tag, "data-delayed-image");
    let image = if delayed.is_empty() {
        showcases::picture(tag)?
    } else {
        delayed.split('?').next()?.to_owned()
    };
    valid_icon(&image, app)?;
    Some(image)
}

fn valid_icon(image: &str, app: u32) -> Option<&str> {
    let (_, path) = showcases::media_source(image)?;
    if !path.starts_with("/economy/image/") {
        if app == 0 {
            path.strip_prefix("/public/images/badges/")?;
        } else {
            let id = path.split_once("/images/items/")?.1.split_once('/')?.0;
            if id.parse().ok() != Some(app) {
                return None;
            }
        }
    }
    Some(image)
}

fn text(row: &str, class: &str) -> String {
    inner(row, class).map_or_else(String::new, |s| visible_text(s, 128))
}

fn item(row: &str, (app, badge_id, _): (u32, u32, bool)) -> Option<Item> {
    let description = inner(row, "badge_info_description")?;
    let title = text(description, "badge_info_title");
    if title.is_empty() {
        return None;
    }
    let date = text(description, "badge_info_unlocked");
    let unlocked = date
        .strip_prefix("Дата получения:")
        .or_else(|| date.strip_prefix("Unlocked "))
        .unwrap_or(&date)
        .trim()
        .to_owned();
    // The unlabelled div between the badge title and the date contains
    // "[level,] XP". A comma can also be the thousands separator.
    let raw = visible_text(&description.replace(['\n', '\r', '\t'], " "), 384);
    let meta = raw
        .strip_prefix(&title)
        .and_then(|s| s.strip_suffix(&date))
        .unwrap_or_default()
        .trim();
    let (level, xp) = meta
        .split_once(',')
        .filter(|(left, _)| left.contains("уровень") || left.starts_with("Level "))
        .unwrap_or(("", meta));
    let category = inner(row, "badge_title")
        .map(|s| visible_text(s.split("<span").next().unwrap_or_default(), 100))
        .unwrap_or_default();
    let detail = [category.as_str(), level.trim()]
        .into_iter()
        .filter(|s| !s.is_empty() && *s != title)
        .collect::<Vec<_>>()
        .join(" · ");
    Some(Item {
        badge: Badge {
            app,
            title,
            detail,
            image: icon(row, app)?,
            favorite: false,
        },
        favorite_key: (app == 0).then_some(Favorite::Community(badge_id)),
        xp: xp.trim().to_owned(),
        unlocked,
    })
}

fn percent(summary: &str) -> Option<u8> {
    let (bar, _) = elements(summary, "profile_xp_block_remaining_bar_progress").next()?;
    attr(bar, "style").split(';').find_map(|rule| {
        let (key, value) = rule.split_once(':')?;
        if key.trim() != "width" {
            return None;
        }
        value
            .trim()
            .strip_suffix('%')?
            .parse()
            .ok()
            .filter(|n| *n <= 100)
    })
}

fn listing(html: &str, path: &str, page: u32) -> Result<Page, &'static str> {
    if community::private(html) {
        return Err(HIDDEN);
    }
    let profile = format!("https://steamcommunity.com{path}");
    let heading = inner(html, "profile_small_header_text").ok_or(UNAVAILABLE)?;
    let expected = format!("{profile}/badges");
    if !tags(heading).any(|tag| attr(tag, "href").trim_end_matches('/') == expected) {
        return Err(UNAVAILABLE);
    }
    let more = if let Some(links) = inner(html, "profile_paging") {
        if inner(links, "page_current").and_then(|s| s.trim().parse().ok()) != Some(page) {
            return Err(UNAVAILABLE);
        }
        page < MAX_PAGE
            && elements(links, "pagelink")
                .any(|(_, n)| n.trim().parse::<u32>().is_ok_and(|n| n > page))
    } else if page == 1 {
        false
    } else {
        return Err(UNAVAILABLE);
    };
    let sheet = inner(html, "badges_sheet").ok_or(UNAVAILABLE)?;
    let mut keys = HashSet::new();
    let mut items = Vec::new();
    for (_, row) in elements(sheet, "badge_row").take(PAGE_SIZE) {
        if let Some(key) = badge_key(row, &profile) {
            if let Some(item) = item(row, key).filter(|_| keys.insert(key)) {
                items.push(item);
            }
        }
    }
    if items.is_empty() && (page != 1 || more || sheet.contains("badge_row")) {
        return Err(UNAVAILABLE);
    }
    let summary = inner(html, "profile_xp_block").unwrap_or_default();
    Ok(Page {
        items,
        more,
        level: inner(summary, "profile_xp_block_level")
            .and_then(|block| inner(block, "friendPlayerLevelNum"))
            .map(str::trim)
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse().ok()),
        xp: text(summary, "profile_xp_block_xp"),
        remaining: text(summary, "profile_xp_block_remaining"),
        percent: percent(summary),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = "/id/sample";
    const ICON: &str =
        "https://shared.akamai.steamstatic.com/community_assets/images/items/42/badge.png";
    const AWARD: &str =
        "https://community.fastly.steamstatic.com/public/images/badges/13_gamecollector/250_80.png";
    const OWNER: u64 = 76561197960265770;

    fn row(href: &str, icon: &str) -> String {
        format!(
            r#"<div class="badge_row is_link">
          <a class="badge_row_overlay" href="https://steamcommunity.com{PROFILE}/{href}"></a>
          <div class="badge_title">Game &amp; One &nbsp;<span class="badge_view_details">Подробнее</span></div>
          <div class="badge_info"><div class="badge_info_image">
          <img src="https://community.akamai.steamstatic.com/public/shared/images/trans.gif"
               class="badge_icon" data-delayed-image="{icon}?v=4"></div>
          <div class="badge_info_description"><div class="badge_info_title">Механик</div>
          <div>5-й уровень,
            1,500 ед. опыта</div>
          <div class="badge_info_unlocked">Дата получения: 18 дек в 9:18</div></div></div></div>"#
        )
    }

    fn sheet(rows: &str) -> String {
        format!(
            r#"<div class="profile_small_header_text"><a href="https://steamcommunity.com{PROFILE}/badges/">Значки</a></div>
            <div class="profile_xp_block">
            <span class="profile_xp_block_level">Уровень <span class="friendPlayerLevel lvl_10"><span class="friendPlayerLevelNum">15</span></span></span>
            <span class="profile_xp_block_xp">1,525 ед. опыта</span>
            <div class="profile_xp_block_remaining">75 ед. опыта до 16-го уровня</div>
            <div class="profile_xp_block_remaining_bar_progress" style="width: 25%"></div></div>
            <div class="badges_sheet">{rows}</div>"#
        )
    }

    #[test]
    fn picker_distinguishes_owned_items_from_community_and_game_ids() {
        let value = serde_json::json!({
            "FavoriteBadge": {"communityitemid": "9007199254740993"},
            "rgBadges": {
                "community": {"badgeid": "13", "name": "Первые игры", "icon": AWARD},
                "regular": {"communityitemid": 13, "appid": "42", "name": "Знаток", "icon": ICON},
                "foil": {"communityitemid": "9007199254740993", "appid": 42, "border_color": "1",
                    "name": "Мастер", "icon": format!("{ICON}?v=2"), "xp":"100"},
                "duplicate": {"communityitemid": 13, "appid": 42, "name": "Знаток", "icon": ICON},
                "missing": {"appid": 42, "name": "Нет номера предмета", "icon": ICON}
            }
        });
        let items = editable(&value).unwrap();
        assert_eq!(items.len(), 3);
        assert!(items
            .iter()
            .any(|i| i.favorite_key == Some(Favorite::Community(13))
                && i.badge.app == 0
                && i.badge.image == AWARD));
        assert!(items
            .iter()
            .any(|i| i.favorite_key == Some(Favorite::Item(13))
                && i.badge.app == 42
                && !i.badge.favorite));
        let foil = items.iter().find(|i| i.badge.favorite).unwrap();
        assert_eq!(foil.favorite_key, Some(Favorite::Item(9007199254740993)));
        assert_eq!(foil.badge.image, ICON);
        assert_eq!(foil.badge.detail, "Металлический значок");
        assert_eq!(foil.xp, "100 ед. опыта");
    }

    #[test]
    fn picker_rejects_bad_keys_or_incomplete_responses_and_strips_untrusted_icons() {
        use serde_json::json;
        assert!(editable(&json!({"rgBadges": []})).unwrap().is_empty());
        assert!(editable(&json!({})).is_err());
        for invalid in [
            json!({"badgeid": "4294967296", "name": "Overflow"}),
            json!({"badgeid": 0, "name": "Zero"}),
            json!({"communityitemid": "19", "name": "No game"}),
            json!({"communityitemid": "19", "appid": 42, "badgeid": 13, "name": "Ambiguous"}),
            json!({"communityitemid": "bad", "appid": 42, "badgeid": 13, "name": "Wrong type"}),
            json!({"communityitemid": "+19", "appid": 42, "name": "Bad id"}),
        ] {
            assert!(editable(&json!({"rgBadges": {"row": invalid}})).is_err());
        }
        let data = json!({"rgBadges": {
            "wrong_game": {"communityitemid": 19, "appid": 43, "name": "Sample", "icon": ICON},
            "foreign": {"badgeid": 13, "name": "Sample", "icon": "https://other.invalid/i.png"}
        }});
        let items = editable(&data).unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| i.badge.image.is_empty()));
    }

    #[gpui::test]
    fn profile_badge_clicks_open_the_visited_collection(cx: &mut gpui::TestAppContext) {
        use crate::profile::{shelves, Details};
        use crate::{Launcher, P};
        use gpui::{point, px, size};

        for id in [OWNER, OWNER + 1] {
            let owner = id == OWNER;
            let (app, ui) = cx.add_window_view(|window, cx| {
                let mut a = Launcher::new(cx.focus_handle(), std::time::Instant::now());
                window.focus(&a.focus, cx);
                a.rt = crate::runtime::Runtime::preview();
                a.rt.steam.id = Some(OWNER);
                a.rt.prefs.top_nav = owner;
                a.motion = false;
                a.goto(P::SteamProfile);
                if !owner {
                    a.show_steam_profile(id);
                }
                let mut data = Details::default();
                data.public.visibility = community::Visibility::Public;
                data.public.badges.push(Badge {
                    title: "Знаток".into(),
                    favorite: true,
                    ..Default::default()
                });
                if !owner {
                    data.public.total_badges = Some(1);
                    data.public.sidebar_badges.push(0);
                }
                data.showcases.push(showcases::Showcase {
                    kind: showcases::Kind::Badges,
                    title: "Значки".into(),
                    description: String::new(),
                    items: vec![showcases::Item {
                        title: "Знаток".into(),
                        ..Default::default()
                    }],
                    stats: vec![("1".into(), "Значки".into())],
                });
                a.rt.decorations.store(id, data);
                a
            });
            ui.simulate_resize(size(px(if owner { 976. } else { 920. }), px(820.)));
            ui.run_until_parked();
            // Both widths reserve 34 px above the header for Back. The owner
            // has no count or sidebar icons, the friend has a stacked sidebar.
            let top = if owner { 54. } else { 30. } + 34.;
            let targets: &[(f32, f32)] = if owner {
                &[
                    (710., 68.),
                    (709., 262.),
                    (50., 256.),
                    (60., 336.),
                    (50., 413.),
                ]
            } else {
                &[(250., 300.), (246., 386.), (246., 430.), (260., 578.)]
            };
            for &(x, offset) in targets {
                let y = top + offset;
                ui.simulate_click(point(px(x), px(y)), Default::default());
                ui.run_until_parked();
                app.update(ui, |a, cx| {
                    assert_eq!(a.profile_id(), Some(id));
                    assert_eq!(
                        a.profile_shelf().map(|s| s.kind),
                        Some(shelves::Kind::Badges),
                        "profile {id}, click ({x}, {y})"
                    );
                    assert!(a.profile_shelf_back());
                    cx.notify();
                });
                ui.run_until_parked();
            }
        }
    }

    #[test]
    fn level_belongs_to_the_public_xp_block_and_never_uses_the_style_or_target_level() {
        let html = format!(
            r#"<span class="friendPlayerLevelNum">9000</span>{}"#,
            sheet("")
        );
        let level = |html: &str| listing(html, PROFILE, 1).unwrap().level;
        assert_eq!(level(&html), Some(15));
        assert_eq!(level(&html.replace(">15<", ">0<")), Some(0));
        assert_eq!(level(&html.replace(">15<", ">5001<")), Some(5001));
        assert_eq!(level(&html.replace(">15<", ">+15<")), None);
        assert_eq!(level(&html.replace(">15<", ">4294967296<")), None);
        assert_eq!(
            level(&html.replace("profile_xp_block_level", "missing")),
            None
        );
    }

    #[test]
    fn distinguishes_community_game_and_foil_badges_and_reads_delayed_images() {
        let standard = row("gamecards/42/", ICON);
        let foil = row("gamecards/42/?border=1", ICON);
        let award = row("badges/13", AWARD)
            .replace("5-й уровень,", "")
            .replace("Game &amp; One", "Механик");
        let page = listing(
            &sheet(&format!("{award}{standard}{foil}{standard}")),
            PROFILE,
            1,
        )
        .unwrap();
        assert_eq!(page.items.len(), 3);
        assert!(!page.more);
        assert_eq!(page.remaining, "75 ед. опыта до 16-го уровня");
        assert_eq!(page.xp, "1,525 ед. опыта");
        assert_eq!(page.percent, Some(25));
        let first = &page.items[0];
        assert_eq!(first.favorite_key, Some(Favorite::Community(13)));
        assert_eq!(first.badge.image, AWARD);
        assert_eq!(first.badge.app, 0);
        assert!(first.badge.detail.is_empty());
        assert_eq!(first.xp, "1,500 ед. опыта");
        let second = &page.items[1];
        assert_eq!(second.favorite_key, None);
        assert_eq!(second.badge.app, 42);
        assert_eq!(second.badge.title, "Механик");
        assert_eq!(second.badge.detail, "Game & One · 5-й уровень");
        assert_eq!(second.badge.image, ICON);
        assert_eq!(second.unlocked, "18 дек в 9:18");
        assert_eq!(second.xp, "1,500 ед. опыта");
    }

    #[test]
    fn binds_pagination_to_the_returned_page_and_profile() {
        let links = r#"<div class="profile_paging"><span class="page_current">2</span>
            <a class="pagelink">1</a><a class="pagelink">3</a></div>"#;
        let html = format!("{links}{}", sheet(&row("badges/13", AWARD)));
        assert!(listing(&html, PROFILE, 2).unwrap().more);
        assert!(
            !listing(&html.replace(">3<", ">1<"), PROFILE, 2)
                .unwrap()
                .more
        );
        assert!(listing(&html, PROFILE, 1).is_err());
        assert!(listing(&html, "/id/other", 2).is_err());
        assert!(listing(&sheet(""), PROFILE, 1).unwrap().items.is_empty());
        assert!(listing(&sheet(""), PROFILE, 2).is_err());
        assert!(listing(
            &format!(r#"<div class="profile_private_info"></div>{html}"#),
            PROFILE,
            2
        )
        .is_err());
        assert_eq!(
            listing(&html.replace("25%", "130%"), PROFILE, 2)
                .unwrap()
                .percent,
            None
        );
    }

    #[test]
    fn rejects_wrong_app_host_path_or_another_accounts_row() {
        let foreign = row("gamecards/42/", ICON).replace(PROFILE, "/id/other");
        let wrong_id = row("gamecards/43/", ICON);
        let unsafe_host = row("badges/13", "https://other.invalid/img.png");
        let unsafe_path = row("badges/13", &AWARD.replace("badges/", "badges/../"));
        let normal = row("badges/13", AWARD);
        for bad in [foreign, wrong_id, unsafe_host, unsafe_path] {
            assert!(listing(&sheet(&bad), PROFILE, 1).is_err());
            assert_eq!(
                listing(&sheet(&format!("{bad}{normal}")), PROFILE, 1)
                    .unwrap()
                    .items
                    .len(),
                1
            );
        }
        let economy = "https://community.fastly.steamstatic.com/economy/image/abc_123/96fx96f";
        assert_eq!(icon(&row("badges/13", economy), 0).unwrap(), economy);
    }

    #[test]
    fn private_and_mismatched_profiles_stop_before_badge_request() {
        let xml = format!("<profile><steamID64>{OWNER}</steamID64><customURL>sample</customURL><privacyState>public</privacyState></profile>");
        assert_eq!(route(OWNER, &xml).unwrap(), PROFILE);
        assert_eq!(
            route(OWNER, &xml.replace("sample", "../../bad")).unwrap(),
            format!("/profiles/{OWNER}")
        );
        assert!(route(OWNER + 1, &xml).is_err());
        assert!(route(OWNER, &xml.replace("public", "private")).is_err());
        assert!(load(0, 1).is_err());
        assert!(load(OWNER, 0).is_err());
        assert!(load(OWNER, MAX_PAGE + 1).is_err());
    }

    #[test]
    #[ignore = "anonymous public Steam profile with badges, DASH_GALLERY_OWNER"]
    fn public_steam_badges() {
        let owner = std::env::var("DASH_GALLERY_OWNER")
            .unwrap()
            .parse()
            .unwrap();
        let page = load(owner, 1).unwrap();
        assert!((1..=PAGE_SIZE).contains(&page.items.len()));
        let level = page.level.expect("public Steam level in XP block");
        assert!(!page.xp.is_empty() && page.percent.is_some());
        assert!(page.items.iter().all(
            |i| !i.badge.title.is_empty() && showcases::media_source(&i.badge.image).is_some()
        ));
        assert!(page
            .items
            .iter()
            .any(|i| !i.xp.is_empty() && !i.unlocked.is_empty()));
        eprintln!(
            "{} public badges, more {}, level {level}, XP and icons verified",
            page.items.len(),
            page.more
        );
        if page.more {
            let next = load(owner, 2).unwrap();
            assert!(!next.items.is_empty());
            assert_ne!(page.items[0].badge.image, next.items[0].badge.image);
        }
    }
}
