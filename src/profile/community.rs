//! Public Steam Community sections. Never substitute most-played games or
//! recorded friend presence for the order in Steam's recent activity feed.
use super::{showcases, visible_text};
use crate::discussions;

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) enum Visibility {
    #[default]
    Unavailable,
    Private,
    Public,
}

#[derive(Default)]
pub(crate) struct Overview {
    pub visibility: Visibility,
    pub member_since: Option<u16>,
    pub flag: String,
    pub status: String,
    pub in_game: String,
    pub in_game_app: u32,
    pub activity: Vec<Activity>,
    pub fortnight: String,
    pub badges: Vec<Badge>,
    pub sidebar_badges: Vec<usize>,
    pub total_badges: Option<u32>,
    pub awards: Vec<String>,
    pub inventory: bool,
    pub stats: Vec<Stat>,
    pub groups: Vec<Contact>,
    pub friends: Vec<Contact>,
    pub comments: Vec<Comment>,
    pub total_comments: Option<u32>,
}

pub(crate) struct Comment {
    pub name: String,
    pub image: String,
    pub time: String,
    pub text: String,
}

#[derive(Default)]
pub(crate) struct Contact {
    pub name: String,
    pub detail: String,
    pub image: String,
    pub id: Option<u64>,
    pub level: Option<u32>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stat {
    pub label: &'static str,
    pub value: u32,
}

#[derive(Default)]
pub(crate) struct Activity {
    pub app: u32,
    pub title: String,
    pub playtime: String,
    pub last_played: String,
    pub progress: Option<(u32, u32)>,
    pub rare: String,
    pub achievements: Vec<String>,
    pub badge: Option<usize>,
    pub image: String,
}

#[derive(Default)]
pub(crate) struct Badge {
    pub app: u32,
    pub title: String,
    pub detail: String,
    pub image: String,
    pub favorite: bool,
}

// Steam includes literal <br> tags inside quoted tooltip attributes. Share
// the balanced scanner with discussions, even for the short preview rows.
pub(super) fn tags(mut html: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || discussions::next_tag(&mut html).map(|t| t.opening()))
        .filter(|tag| !tag.starts_with("</"))
}

pub(super) fn attr<'a>(mut tag: &'a str, key: &str) -> &'a str {
    discussions::next_tag(&mut tag)
        .and_then(|t| t.attr(key))
        .unwrap_or_default()
}

pub(super) fn elements<'a>(
    html: &'a str,
    class: &'a str,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    discussions::elements(html, class).map(|(tag, body)| (tag.opening(), body))
}

pub(super) fn inner<'a>(section: &'a str, class: &'a str) -> Option<&'a str> {
    elements(section, class).next().map(|(_, body)| body)
}

fn lines(text: &str) -> (String, String) {
    let (a, b) = text.split_once("<br").map_or((text, ""), |(a, b)| {
        (a, b.split_once('>').map_or("", |v| v.1))
    });
    (visible_text(a, 96), visible_text(b, 96))
}

// Steam renders counts with non-breaking spaces in Russian and commas in
// English. Preserve zero, but omit empty, abbreviated and malformed values.
fn count(text: &str) -> Option<u32> {
    let mut groups = text.trim().split([' ', ',']);
    let first = groups.next()?;
    if !first.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut value = first.parse::<u32>().ok()?;
    for group in groups {
        if first.len() > 3 || group.len() != 3 || !group.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        value = value.checked_mul(1000)?.checked_add(group.parse().ok()?)?;
    }
    Some(value)
}

fn link_count(link: &str) -> Option<u32> {
    count(&visible_text(inner(link, "profile_count_link_total")?, 64))
}

fn stat_label(link: &str) -> Option<&'static str> {
    let label = visible_text(inner(link, "count_link_label")?, 64);
    Some(match label.as_str() {
        "Игры" | "Games" => "Игры",
        "Друзья" | "Friends" => "Друзья",
        "Группы" | "Groups" => "Группы",
        "Награды профиля" | "Profile Awards" => "Награды профиля",
        "Достижения" | "Achievements" => "Достижения",
        "Инвентарь" | "Inventory" => "Инвентарь",
        "Скриншоты" | "Screenshots" => "Скриншоты",
        "Видео" | "Videos" => "Видео",
        "Работы в мастерской" | "Workshop Items" => "Работы в мастерской",
        "Обзоры" | "Reviews" => "Обзоры",
        "Руководства" | "Guides" => "Руководства",
        "Иллюстрации" | "Artwork" => "Иллюстрации",
        _ => return None,
    })
}

fn positive_id(part: &str) -> Option<u32> {
    part.split(['/', '?', '#'])
        .next()?
        .parse()
        .ok()
        .filter(|n| *n > 0)
}

const COMMUNITY: &str = "community.fastly.steamstatic.com";
const SHARED: &str = "shared.fastly.steamstatic.com";

// Only image paths on the two Steam CDN hosts are eligible for GPUI loading.
// The loader rechecks the path before the request.
pub(crate) fn media_source(url: &str) -> Option<(&'static str, &str)> {
    let (host, _) = url.strip_prefix("https://")?.split_once('/')?;
    let path = &url[8 + host.len()..];
    if path.len() > 320
        || path.contains("..")
        || !path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_-.".contains(&c))
        || !matches!(
            path.rsplit_once('.')?.1.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif"
        )
    {
        return None;
    }
    let kind = host.strip_suffix(".steamstatic.com")?;
    let prefix = match kind
        .strip_suffix(".fastly")
        .or_else(|| kind.strip_suffix(".akamai"))
        .or_else(|| kind.strip_suffix(".cloudflare"))
        .unwrap_or(kind)
    {
        "community" if path.starts_with("/public/images/badges/") => COMMUNITY,
        "community" if path.starts_with("/public/images/countryflags/") => {
            let code = path
                .strip_prefix("/public/images/countryflags/")?
                .strip_suffix(".gif")?;
            if code.len() != 2 || !code.bytes().all(|c| c.is_ascii_lowercase()) {
                return None;
            }
            COMMUNITY
        }
        "shared"
            if path.starts_with("/steamcommunity/images/items/")
                || path.starts_with("/community_assets/images/items/")
                || path.starts_with("/store_item_assets/steam/apps/")
                || path.starts_with("/steam/apps/") =>
        {
            SHARED
        }
        _ => return None,
    };
    Some((prefix, path))
}

fn image(section: &str) -> Option<(&str, &str)> {
    let tag = tags(section).find(|tag| tag.starts_with("<img"))?;
    let url = attr(tag, "src").split('?').next()?;
    let (_, path) = media_source(url)?;
    Some((url, path))
}

fn avatar(section: &str) -> String {
    // A profile frame can be the first <img> inside an avatar.
    tags(section)
        .filter(|tag| tag.starts_with("<img"))
        .filter_map(showcases::picture)
        .find(|url| url.starts_with("https://avatars."))
        .unwrap_or_default()
}

fn group(section: &str) -> Option<Contact> {
    let name = visible_text(inner(section, "whiteLink")?, 96);
    if name.is_empty() {
        return None;
    }
    Some(Contact {
        name,
        detail: visible_text(
            inner(section, "profile_group_membercount").unwrap_or_default(),
            64,
        ),
        image: avatar(inner(section, "profile_group_avatar").unwrap_or_default()),
        ..Default::default()
    })
}

pub(super) fn mini_id(tag: &str) -> Option<u64> {
    attr(tag, "data-miniprofile")
        .parse::<u32>()
        .ok()
        .map(|account| 0x0110_0001_0000_0000 | u64::from(account))
        .filter(|id| dash_cm::is_person(*id))
}

fn friend(tag: &str, section: &str) -> Option<Contact> {
    let (name, detail) = lines(inner(section, "friendBlockContent")?);
    if name.is_empty() {
        return None;
    }
    Some(Contact {
        name,
        detail,
        image: avatar(inner(section, "playerAvatar").unwrap_or_default()),
        level: inner(section, "friendPlayerLevelNum").and_then(count),
        id: mini_id(tag),
    })
}

fn comment_visible(tag: &str) -> bool {
    attr(tag, "style").trim().is_empty()
        && attr(tag, "aria-hidden") != "true"
        && !tag.contains(" hidden")
}

fn comment_block<'a>(section: &'a str, class: &'static str) -> Option<&'a str> {
    let (tag, body) = elements(section, class).next()?;
    comment_visible(tag).then_some(body)
}

pub(super) fn comment(tag: &str, section: &str) -> Option<Comment> {
    // Only the ordinary, visible rows in the public thread are displayed.
    // Ignore deleted / collapsed variants and any hidden template content.
    if !comment_visible(tag)
        || attr(tag, "class")
            .split_ascii_whitespace()
            .any(|c| !matches!(c, "commentthread_comment" | "responsive_body_text"))
    {
        return None;
    }
    let name = visible_text(inner(section, "commentthread_author_link")?, 96);
    let text = showcases::rich_text(
        comment_block(section, "commentthread_comment_text")?,
        1000,
        "\n",
    );
    if name.is_empty() || text.is_empty() {
        return None;
    }
    let time = elements(section, "commentthread_comment_timestamp")
        .map(|(_, value)| visible_text(value, 80))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    Some(Comment {
        name,
        text,
        time,
        image: avatar(inner(section, "commentthread_comment_avatar").unwrap_or_default()),
    })
}

fn achievement(section: &str, app: u32) -> Option<String> {
    let image = showcases::picture(tags(section).find(|tag| tag.starts_with("<img"))?)?;
    let (_, path) = showcases::media_source(&image)?;
    let image_app = positive_id(path.split_once("/images/apps/")?.1)?;
    (image_app == app).then_some(image)
}

fn progress(summary: &str) -> Option<(u32, u32)> {
    // The sibling num_rare span has a third count, separate from progress.
    let text = visible_text(inner(summary, "whiteLink").unwrap_or(summary), 96);
    let mut values = text
        .split(|c: char| !c.is_ascii_digit() && !matches!(c, ' ' | ','))
        .filter(|s| !s.trim().is_empty());
    let (earned, total) = (count(values.next()?)?, count(values.next()?)?);
    (total != 0 && earned <= total && values.next().is_none()).then_some((earned, total))
}

fn game(section: &str) -> Option<Activity> {
    let (tag, link) = elements(section, "game_name").next()?;
    let href = std::iter::once(tag)
        .chain(tags(link))
        .map(|t| attr(t, "href"))
        .find(|href| !href.is_empty())?;
    let app = positive_id(
        href.strip_prefix("https://steamcommunity.com/app/")
            .or_else(|| href.strip_prefix("https://store.steampowered.com/app/"))?,
    )?;
    let title = visible_text(link, 128);
    if title.is_empty() {
        return None;
    }
    let (playtime, last_played) = lines(inner(section, "game_info_details").unwrap_or_default());
    let summary = inner(section, "game_info_achievement_summary").unwrap_or_default();
    let achievements = elements(section, "game_info_achievement")
        .take(5)
        .filter_map(|(_, body)| achievement(body, app))
        .collect();
    let image = inner(section, "game_info_cap")
        .and_then(image)
        .filter(|(_, path)| {
            path.split_once("/steam/apps/")
                .and_then(|p| positive_id(p.1))
                == Some(app)
        })
        .map_or_else(String::new, |(url, _)| url.to_owned());
    Some(Activity {
        app,
        title,
        playtime,
        last_played,
        progress: progress(summary),
        rare: visible_text(inner(summary, "num_rare").unwrap_or_default(), 64),
        achievements,
        badge: None,
        image,
    })
}

fn badge(tag: &str, section: &str, favorite: bool) -> Option<Badge> {
    let (url, path) = image(section)?;
    let app = if path.starts_with("/public/images/badges/") {
        0
    } else {
        positive_id(path.split_once("/images/items/")?.1)?
    };
    let icon = elements(section, "favorite_badge_icon")
        .next()
        .map_or(tag, |(icon, _)| icon);
    let tooltip = attr(icon, "data-tooltip-html")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    let (mut title, mut detail) = lines(&tooltip);
    if let Some(text) = inner(section, "name").filter(|s| !s.trim().is_empty()) {
        title = visible_text(text, 96);
    }
    if let Some(text) = inner(section, "xp").filter(|s| !s.trim().is_empty()) {
        detail = visible_text(text, 80);
    }
    if title.is_empty() {
        return None;
    }
    Some(Badge {
        app,
        title,
        detail,
        image: url.to_owned(),
        favorite,
    })
}

fn add_badge(badges: &mut Vec<Badge>, row: Badge) -> usize {
    // The same item can arrive on different Steam CDNs in the three sections.
    if let Some(i) = badges.iter().position(|b| {
        if row.app == 0 {
            media_source(&b.image) == media_source(&row.image)
        } else {
            b.app == row.app && b.image.rsplit('/').next() == row.image.rsplit('/').next()
        }
    }) {
        return i;
    }
    badges.push(row);
    badges.len() - 1
}

pub(super) fn private(section: &str) -> bool {
    (section.contains("profile_private") || section.contains("private_profile"))
        && tags(section).any(|tag| {
            attr(tag, "class").split_ascii_whitespace().any(|class| {
                class.starts_with("profile_private_info")
                    || matches!(class, "profile_private" | "private_profile")
            })
        })
}

pub(super) fn overview(header: &str, html: &str) -> Overview {
    if private(header) || private(html) {
        return Overview {
            visibility: Visibility::Private,
            ..Default::default()
        };
    }
    let content = inner(html, "profile_content").unwrap_or_default();
    let sidebar = inner(content, "profile_rightcol").unwrap_or(content);
    let (presence_tag, presence) = elements(sidebar, "profile_in_game")
        .next()
        .unwrap_or_default();
    let mut result = Overview {
        visibility: Visibility::Public,
        flag: inner(header, "header_location")
            .and_then(image)
            .filter(|(_, path)| path.starts_with("/public/images/countryflags/"))
            .map(|(url, _)| url.to_owned())
            .unwrap_or_default(),
        status: visible_text(
            inner(presence, "profile_in_game_header").unwrap_or_default(),
            80,
        ),
        in_game: visible_text(
            inner(presence, "profile_in_game_name").unwrap_or_default(),
            128,
        ),
        in_game_app: std::iter::once(presence_tag)
            .chain(tags(presence))
            .find_map(showcases::game_id)
            .unwrap_or_default(),
        ..Default::default()
    };
    for (_, link) in elements(sidebar, "profile_count_link").take(32) {
        let Some(label) = stat_label(link) else {
            continue;
        };
        // Steam deliberately leaves the inventory link's count blank.
        result.inventory |= label == "Инвентарь";
        let Some(value) = link_count(link) else {
            continue;
        };
        if !result.stats.iter().any(|s| s.label == label) {
            result.stats.push(Stat { label, value });
        }
    }
    if let Some(awards) = inner(sidebar, "profile_awards") {
        result.awards = elements(awards, "award_icon")
            .take(4)
            .filter_map(|(tag, _)| showcases::picture(tag))
            .filter(|url| url.contains("/public/images/loyalty/reactions/still/"))
            .collect();
    }
    if let Some(groups) = inner(sidebar, "profile_group_links") {
        result.groups = elements(groups, "profile_group")
            .take(3)
            .filter_map(|(_, section)| group(section))
            .collect();
    }
    if let Some(friends) = inner(sidebar, "profile_topfriends") {
        result.friends = elements(friends, "friendBlock")
            .take(6)
            .filter_map(|(tag, section)| friend(tag, section))
            .collect();
    }
    if let Some(thread) = comment_block(content, "profile_comment_area") {
        result.total_comments = inner(thread, "commentthread_allcommentslink")
            .map(|link| visible_text(link, 128))
            .and_then(|label| count(label.trim_matches(|c: char| !c.is_ascii_digit())));
        if let Some(comments) = comment_block(thread, "commentthread_comment_container")
            .and_then(|block| comment_block(block, "commentthread_comments"))
        {
            result.comments = elements(comments, "commentthread_comment")
                .take(6)
                .filter_map(|(tag, section)| comment(tag, section))
                .collect();
        }
    }
    if let Some(favorite) =
        elements(header, "favorite_badge").find_map(|(tag, body)| badge(tag, body, true))
    {
        result.badges.push(favorite);
    }
    if let Some(group) = inner(sidebar, "profile_badges") {
        result.total_badges = link_count(group);
        for row in elements(group, "profile_badges_badge")
            .take(8)
            .filter_map(|(tag, body)| badge(tag, body, false))
        {
            let index = add_badge(&mut result.badges, row);
            result.sidebar_badges.push(index);
            if result.sidebar_badges.len() == 4 {
                break;
            }
        }
    }
    if let Some(recent) = inner(content, "recent_games") {
        for (_, section) in elements(recent, "recent_game").take(6) {
            let Some(mut item) = game(section) else {
                continue;
            };
            if result.activity.iter().any(|row| row.app == item.app) {
                continue;
            }
            if let Some(row) = elements(section, "game_info_badge")
                .next()
                .and_then(|(tag, body)| badge(tag, body, false))
                .filter(|b| b.app == item.app)
            {
                item.badge = Some(add_badge(&mut result.badges, row));
            }
            result.activity.push(item);
            if result.activity.len() == 3 {
                break;
            }
        }
        let summary = visible_text(
            inner(content, "recentgame_recentplaytime")
                .or_else(|| inner(content, "recentgame_quicklinks"))
                .unwrap_or_default(),
            72,
        );
        if summary.bytes().any(|c| c.is_ascii_digit()) {
            result.fortnight = summary;
        }
        if result.in_game_app == 0 && !result.in_game.is_empty() {
            result.in_game_app = result
                .activity
                .iter()
                .find(|row| row.title == result.in_game)
                .map_or(0, |row| row.app);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTENT: &str = r#"<div class="profile_content has_profile_background">
        <div class="profile_badges"><span class="profile_count_link_total">45</span>
          <div class="profile_badges_badge " data-tooltip-html="Explorer&lt;br&gt;Level 1">
            <img src="https://community.fastly.steamstatic.com/public/images/badges/generic/test.png">
          </div>
          <div class="profile_badges_badge last" data-tooltip-html="Game badge">
            <img src="https://shared.fastly.steamstatic.com/steamcommunity/images/items/42/card.png">
          </div>
        </div>
        <div class="recentgame_quicklinks"><div>3 ч. за 2 недели</div></div>
        <div class="recent_games">
          <div class="recent_game"><div class="game_info_cap"><img src="https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/42/aa/capsule_184x69.jpg"></div>
            <div class="game_info_details">19 ч. всего<br>Вчера</div>
            <div class="game_name"><a class="whiteLink" href="https://steamcommunity.com/app/42">One &amp; Two</a></div>
            <div class="game_info_achievement_summary"><a>6 из 20</a></div>
          </div>
          <div class="recent_game"><div class="game_name"><a href="https://unrelated.test/app/900">Invalid</a></div></div>
          <div class="recent_game in_game"><div class="game_name"><a href="https://store.steampowered.com/app/73/">Three</a></div></div>
          <div class="recent_game"><div class="game_name"><a href="https://steamcommunity.com/app/42">Duplicate</a></div></div>
        </div>
        <div class="favoritegame_showcase"><div class="game_name"><a href="https://steamcommunity.com/app/900">Not recent</a></div></div>
    </div>"#;

    #[test]
    fn badge_media_preserves_the_original_case_of_the_path() {
        let path =
            "/community_assets/images/items/405000/0123456789012345678901234567890123456789.PNG";
        let url = format!("https://{SHARED}{path}");
        assert_eq!(media_source(&url), Some((SHARED, path)));
        assert_eq!(media_source(&format!("{url}.js")), None);
        assert_eq!(media_source(&url.replace(SHARED, "example.org")), None);
    }

    #[test]
    fn reads_only_the_recent_feed_in_server_order_and_scopes_missing_data() {
        let profile = overview("", CONTENT);
        assert_eq!(profile.activity.len(), 2);
        assert_eq!(profile.fortnight, "3 ч. за 2 недели");
        let first = &profile.activity[0];
        assert_eq!(first.title, "One & Two");
        assert_eq!(first.app, 42);
        assert_eq!(first.progress, Some((6, 20)));
        assert_eq!(first.playtime, "19 ч. всего");
        assert_eq!(first.last_played, "Вчера");
        assert!(first.image.ends_with("capsule_184x69.jpg"));
        assert_eq!(profile.activity[1].app, 73);
        assert!(profile.activity[1].playtime.is_empty() && profile.activity[1].progress.is_none());
    }

    #[test]
    fn favorite_badge_is_promoted_once_and_private_profiles_hide_both_sections() {
        let header = r#"<div class="favorite_badge">
            <div class="favorite_badge_icon"><img src="https://shared.fastly.steamstatic.com/steamcommunity/images/items/42/card.png"></div>
            <div class="name ellipsis">Badge 42</div><div class="xp">100 XP</div>
        </div>"#;
        let profile = overview(header, CONTENT);
        assert_eq!(profile.total_badges, Some(45));
        assert_eq!(profile.badges.len(), 2);
        assert_eq!(profile.sidebar_badges, [1, 0]);
        assert!(profile.badges[0].favorite);
        assert_eq!(profile.badges[0].app, 42);
        assert_eq!(profile.badges[0].title, "Badge 42");
        assert_eq!(profile.badges[1].detail, "Level 1");
        let private = overview(
            r#"<div class="profile_private_info">Private</div>"#,
            CONTENT,
        );
        assert_eq!(private.visibility, Visibility::Private);
        assert!(
            private.activity.is_empty()
                && private.badges.is_empty()
                && private.total_badges.is_none()
        );
    }

    #[test]
    fn sidebar_preserves_public_counts_only_once_and_keeps_badges_separate() {
        let html = r#"<div class='profile_content'>
            <div class="profile_awards"><div data-panel="{}" class="profile_count_link ellipsis">
                <a><span class="count_link_label">Награды профиля</span>&nbsp;
                <span class="profile_count_link_total">1 305</span></a>
            </div></div>
            <div class="profile_badges"><div class="profile_count_link">
                <span class="count_link_label">Значки</span><span class="profile_count_link_total">2,041</span>
            </div></div>
            <div class="profile_count_link"><span class="count_link_label">Инвентарь</span>
                <span class="profile_count_link_total">&nbsp; <!-- blank by design --></span>
            </div>
            <div class="profile_count_link"><span class="count_link_label">Игры</span>
                <span class="profile_count_link_total">1&nbsp;234</span>
            </div>
            <div class="profile_count_link"><span class="count_link_label">Friends</span>
                <span class="profile_count_link_total">0</span>
            </div>
            <div class="profile_count_link"><span class="count_link_label">Друзья</span>
                <span class="profile_count_link_total">33</span>
            </div>
            <div class="profile_count_link"><span class="count_link_label">Скриншоты</span>
                <span class="profile_count_link_total">3 / 10</span>
            </div>
        </div>"#;
        let profile = overview("", html);
        assert_eq!(profile.total_badges, Some(2041));
        assert!(profile.inventory);
        assert_eq!(
            profile.stats,
            [
                Stat {
                    label: "Награды профиля",
                    value: 1305
                },
                Stat {
                    label: "Игры",
                    value: 1234
                },
                Stat {
                    label: "Друзья",
                    value: 0
                },
            ]
        );
        for invalid in ["", "+1", "3,2", "1 +10", "4 294 967 296", "нет"] {
            assert_eq!(count(invalid), None);
        }
    }

    #[test]
    fn quoted_tooltips_link_badges_and_recent_game_badges_stay_scoped() {
        let header = r#"<a href="/badges/1" class="favorite_badge">
            <div class="favorite_badge_icon" data-tooltip-html="Explorer<br>
                Level 1"><img src="https://community.akamai.steamstatic.com/public/images/badges/generic/test.png?v=2"></div>
            <div class="favorite_badge_description"><div class="name ellipsis">Explorer</div>
                <div class="xp">1,000 ед. опыта</div></div>
        </a>"#;
        let html = CONTENT.replace(
            r#"<div class="game_info_achievement_summary"><a>6 из 20</a></div>"#,
            r#"<span class="game_info_achievement_summary">
                <a class="whiteLink">Достижения: 1 222 из 2 000</a></span>
            <div class="game_info_badge">
                <div class="game_info_badge_icon"><img src="https://shared.fastly.steamstatic.com/community_assets/images/items/42/extra.png"></div>
                <div class="name"><a>Game badge II</a></div><div class="xp">500 XP</div>
            </div>"#,
        ).replace("Explorer&lt;br&gt;Level 1", "Explorer<br>Level 1");
        let profile = overview(header, &html);
        assert_eq!(profile.badges.len(), 3);
        assert_eq!(profile.badges[0].detail, "1,000 ед. опыта");
        assert_eq!(profile.badges[2].title, "Game badge II");
        assert_eq!(profile.badges[2].detail, "500 XP");
        assert_eq!(profile.sidebar_badges, [0, 1]);
        assert_eq!(profile.activity[0].badge, Some(2));
        assert_eq!(profile.activity[0].progress, Some((1222, 2000)));
        let mismatch = html.replace("42/extra.png", "99/extra.png");
        assert_eq!(overview(header, &mismatch).badges.len(), 2);
        let icon = header
            .split_once(r#"<div class="favorite_badge_description">"#)
            .unwrap()
            .0;
        let missing_description = format!("{icon}</a>");
        let fallback = overview(&missing_description, "");
        assert_eq!(fallback.badges[0].title, "Explorer");
        assert_eq!(fallback.badges[0].detail, "Level 1");
    }

    #[test]
    fn sidebar_scopes_profile_presence_awards_groups_and_friends() {
        let header = r#"<div class="header_location"><img class="profile_flag"
            src="https://community.fastly.steamstatic.com/public/images/countryflags/jp.gif">Japan</div>"#;
        let html = r#"<div class="profile_content">
            <div class="profile_rightcol">
                <div class="profile_in_game persona in-game">
                    <div class="profile_in_game_header">В игре</div>
                    <div class="profile_in_game_name"><a href="https://steamcommunity.com/app/42">One &amp; Two</a></div>
                </div>
                <div class="profile_awards">
                    <img class="award_icon small" src="https://store.fastly.steamstatic.com/public/images/loyalty/reactions/still/24.png?v=5">
                    <img class="award_icon small" src="https://unrelated.test/public/images/loyalty/reactions/still/1.png">
                </div>
                <div class="profile_group_links">
                    <div class="profile_group profile_primary_group">
                        <div class="profile_group_avatar"><a><img src="https://avatars.fastly.steamstatic.com/0123456789abcdef0123456789abcdef01234567_medium.jpg"></a></div>
                        <a class="whiteLink">Test group</a>
                        <div class="profile_group_membercount">2 участника</div>
                    </div>
                </div>
                <div class="profile_topfriends">
                    <div class="friendBlock persona online" data-miniprofile="42">
                        <div class="friendPlayerLevel"><span class="friendPlayerLevelNum">23</span></div>
                        <div class="playerAvatar"><img src="https://unrelated.test/avatar.jpg"></div>
                        <div class="friendBlockContent">User<br><span class="friendSmallText">В сети</span></div>
                    </div>
                    <div class="friendBlock" data-miniprofile="4294967296"><div class="friendBlockContent">Another</div></div>
                </div>
            </div>
            <div class="profile_leftcol"><div class="profile_count_link"><span class="count_link_label">Friends</span>
                <span class="profile_count_link_total">35</span></div></div>
        </div>"#;
        let result = overview(header, html);
        assert!(result.flag.ends_with("/jp.gif"));
        assert_eq!(result.status, "В игре");
        assert_eq!(result.in_game, "One & Two");
        assert_eq!(result.in_game_app, 42);
        assert_eq!(result.awards.len(), 1);
        assert!(result.awards[0].ends_with("/24.png"));
        assert!(result.stats.is_empty());
        assert_eq!(result.groups[0].name, "Test group");
        assert_eq!(result.groups[0].detail, "2 участника");
        assert!(result.groups[0].image.ends_with("_medium.jpg"));
        assert_eq!(result.friends[0].name, "User");
        assert_eq!(result.friends[0].detail, "В сети");
        assert_eq!(result.friends[0].level, Some(23));
        assert_eq!(result.friends[0].id, Some(0x0110_0001_0000_002a));
        assert!(result.friends[0].image.is_empty());
        assert!(result.friends[1].id.is_none());
        let private = overview(
            header,
            &format!("{html}<div class='profile_private_info'></div>"),
        );
        assert!(private.flag.is_empty() && private.status.is_empty() && private.in_game.is_empty());
        assert_eq!(private.in_game_app, 0);
        assert!(
            private.friends.is_empty() && private.groups.is_empty() && private.awards.is_empty()
        );
    }

    #[test]
    fn public_presence_only_resolves_a_matching_steam_game() {
        let html = CONTENT.replace("<div class=\"recent_games\">", r#"
            <div class="profile_in_game">
                <div class="profile_in_game_name"><a href="https://invalid.test/app/99">One &amp; Two</a></div>
            </div><div class="recent_games">"#);
        assert_eq!(overview("", &html).in_game_app, 42);
        let unknown = html.replacen("One &amp; Two", "Other title", 1);
        assert_eq!(overview("", &unknown).in_game_app, 0);
    }

    #[test]
    fn public_comments_ignore_frames_hidden_rows_and_embedded_scripts() {
        let row = r#"<div class="commentthread_comment responsive_body_text" style="">
            <div class="commentthread_comment_avatar playerAvatar">
                <div class="profile_avatar_frame"><img src="https://shared.fastly.steamstatic.com/community_assets/images/items/42/card.png"></div>
                <a><img src="https://avatars.fastly.steamstatic.com/0123456789abcdef0123456789abcdef01234567.jpg"></a>
            </div>
            <a class="commentthread_author_link"><bdi>Player</bdi></a>
            <div class="commentthread_comment_timestamp"></div>
            <div class="commentthread_comment_timestamp">Вчера в 19:37&nbsp;</div>
            <div class="commentthread_comment_text">Спасибо!<br><img class="emoticon" alt=":heart:"><script>ignore()</script></div>
        </div>"#;
        let deleted = row.replace("responsive_body_text", "deleted");
        let hidden = row.replace("style=\"\"", "style=\"display:none\"");
        let html = format!(
            r#"<div class="profile_content"><div class="profile_comment_area">
            <a class="commentthread_allcommentslink">Все комментарии (<span>12&nbsp;305</span>)</a>
            <div class="commentthread_comment_container">
                <div class="commentthread_comments">{deleted}{hidden}{row}</div>
            </div>
        </div>{row}</div>"#
        );
        let result = overview("", &html);
        assert_eq!(result.total_comments, Some(12305));
        assert_eq!(result.comments.len(), 1);
        let comment = &result.comments[0];
        assert_eq!(comment.name, "Player");
        assert_eq!(comment.time, "Вчера в 19:37");
        assert_eq!(comment.text, "Спасибо!\n:heart:");
        assert!(comment.image.ends_with(".jpg"));
        let hidden = html.replace(
            "class=\"commentthread_comment_container\"",
            "class=\"commentthread_comment_container\" hidden",
        );
        assert!(overview("", &hidden).comments.is_empty());
        let private = overview("<div class='profile_private'></div>", &html);
        assert!(private.comments.is_empty() && private.total_comments.is_none());
    }

    #[test]
    fn rare_count_and_cross_app_icons_do_not_change_game_progress() {
        let html = CONTENT.replace("<a>6 из 20</a>", r#"<a class="whiteLink">Достижения: 6 из 20</a>
            <span class="num_rare">Редкие: 2</span>
            <div class="game_info_achievement"><img src="https://shared.fastly.steamstatic.com/community_assets/images/apps/42/0123456789abcdef0123456789abcdef01234567.jpg"></div>
            <div class="game_info_achievement"><img src="https://shared.fastly.steamstatic.com/community_assets/images/apps/73/0123456789abcdef0123456789abcdef01234567.jpg"></div>"#);
        let profile = overview("", &html);
        let game = &profile.activity[0];
        assert_eq!(game.progress, Some((6, 20)));
        assert_eq!(game.rare, "Редкие: 2");
        assert_eq!(game.achievements.len(), 1);
        assert!(game.achievements[0].contains("/apps/42/"));
    }

    #[test]
    fn private_notice_anywhere_in_markup_redacts_all_sections() {
        let header = r#"<div class="favorite_badge"><img src="https://community.fastly.steamstatic.com/public/images/badges/generic/icon.png">
            <div class="name">Private badge</div></div>"#;
        let sidebar = r#"<div class="profile_count_link"><span class="count_link_label">Игры</span>
            <span class="profile_count_link_total">7</span></div>"#;
        let html = CONTENT.replace(
            "<div class=\"profile_badges\">",
            &format!("{sidebar}<div class=\"profile_badges\">"),
        );
        let marker = "<div class='notice profile_private_info'>Закрыто</div>";
        let public = overview(
            header,
            &format!("<!-- {marker} --><script>{marker}</script>{html}"),
        );
        assert_eq!(public.visibility, Visibility::Public);
        assert_eq!(public.stats.len(), 1);
        let private = overview(header, &format!("{html}{marker}"));
        assert_eq!(private.visibility, Visibility::Private);
        assert!(
            private.stats.is_empty() && private.badges.is_empty() && private.total_badges.is_none()
        );
        assert!(private.activity.is_empty() && private.fortnight.is_empty());
    }

    #[test]
    fn media_is_limited_to_steam_images_and_the_correct_game() {
        for url in [
            "https://shared.fastly.steamstatic.com/steam/apps/1/../../bad.png",
            "http://community.fastly.steamstatic.com/public/images/badges/a.jpg",
            "https://fake.shared.fastly.steamstatic.com/steam/apps/1/file.jpg",
            "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/1/file.svg",
            "https://shared.fastly.steamstatic.com/steam/apps/1/file.jpg?target=other",
            "https://community.fastly.steamstatic.com/public/images/countryflags/long.gif",
            "https://community.fastly.steamstatic.com/public/images/countryflags/us.jpg",
        ] {
            assert!(media_source(url).is_none());
        }
        let profile = overview("", &CONTENT.replace("/apps/42/", "/apps/3/"));
        assert!(profile.activity[0].image.is_empty());
    }
}

#[cfg(feature = "previews")]
pub(super) fn preview(private: bool) -> Overview {
    if private {
        return Overview {
            visibility: Visibility::Private,
            ..Default::default()
        };
    }
    let activity = [
        (1091500, "Cyberpunk 2077", "74 ч. всего", "Сегодня", 38, 57),
        (367520, "Hollow Knight", "29 ч. всего", "Вчера", 25, 63),
        (
            1174180,
            "Red Dead Redemption 2",
            "58 ч. всего",
            "3 дня назад",
            16,
            51,
        ),
    ]
    .into_iter()
    .map(|(app, title, time, last, earned, total)| Activity {
        app,
        title: title.into(),
        playtime: time.into(),
        last_played: last.into(),
        progress: Some((earned, total)),
        ..Default::default()
    })
    .collect();
    let badges = [
        ("Коллекционер игр", "124 ед. опыта"),
        ("Годы службы", "8 лет в Steam"),
        ("Зимняя распродажа", "100 ед. опыта"),
        ("Лидер сообщества", "500 ед. опыта"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (name, detail))| Badge {
        title: name.into(),
        detail: detail.into(),
        favorite: i == 0,
        ..Default::default()
    })
    .collect();
    Overview {
        visibility: Visibility::Public,
        status: "В сети".into(),
        member_since: Some(2018),
        fortnight: "18 ч. за 2 недели".into(),
        activity,
        badges,
        inventory: true,
        sidebar_badges: vec![1, 2, 3, 0],
        groups: vec![Contact {
            name: "Steam Community".into(),
            detail: "1 208 участников".into(),
            ..Default::default()
        }],
        comments: vec![Comment {
            name: "Илья".into(),
            image: String::new(),
            time: "Сегодня в 14:32".into(),
            text: "Спасибо за игру! В выходные продолжим?".into(),
        }],
        total_badges: Some(34),
        stats: [
            ("Награды профиля", 9),
            ("Игры", 124),
            ("Скриншоты", 82),
            ("Обзоры", 12),
            ("Группы", 7),
            ("Друзья", 56),
        ]
        .into_iter()
        .map(|(label, value)| Stat { label, value })
        .collect(),
        ..Default::default()
    }
}
