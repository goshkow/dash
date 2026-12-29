//! Public Steam showcases. A type can occur more than once. Keep both the
//! sections and their slots in document order, including repeated artwork.
use super::community::{self, attr, elements, inner, tags};
use crate::{article_data::decoded, discussions::plain};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Artwork,
    FeaturedArtwork,
    Screenshots,
    Video,
    Workshop,
    WorkshopCollection,
    FavoriteGame,
    GameCollector,
    Completionist,
    Achievements,
    RareAchievements,
    Badges,
    Items,
    Trades,
    Text,
    Review,
    Guide,
    Guides,
    Group,
    Award,
    Replay,
    Salien,
    Other,
}

impl Kind {
    pub(crate) fn is_game(self) -> bool {
        matches!(
            self,
            Self::FavoriteGame
                | Self::GameCollector
                | Self::Completionist
                | Self::Review
                | Self::Replay
        )
    }
}

pub(crate) struct Showcase {
    pub kind: Kind,
    pub title: String,
    pub description: String,
    pub items: Vec<Item>,
    pub stats: Vec<(String, String)>,
}

#[derive(Default)]
pub(crate) struct Item {
    pub app: u32,
    pub guide: Option<u64>,
    pub title: String,
    pub detail: String,
    pub image: String,
}

impl Item {
    // Missing, mismatched and Steam-restricted images must not be used to
    // reconstruct a title. Require a validated capsule for the same app.
    pub(crate) fn unnamed_capsule(&self) -> bool {
        self.app > 0
            && self.title.is_empty()
            && community::media_source(&self.image)
                .and_then(|(_, path)| {
                    path.strip_prefix("/store_item_assets/steam/apps/")
                        .or_else(|| path.strip_prefix("/steam/apps/"))
                })
                .and_then(|tail| number(tail.split_once('/')?.0))
                == Some(self.app)
    }
}

const UGC: &str = "images.steamusercontent.com";

fn number(s: &str) -> Option<u32> {
    if !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().filter(|n| *n > 0)
}

fn hash(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

// Steam may serve only the transformed variant of an artwork. Retain the
// original size and letterboxing parameters, never an arbitrary query string.
fn ugc_path(path: &str) -> bool {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let Some((id, digest)) = path
        .strip_prefix("/ugc/")
        .and_then(|s| s.strip_suffix('/'))
        .and_then(|s| s.split_once('/'))
    else {
        return false;
    };
    if !hash(digest)
        || !id.bytes().all(|c| c.is_ascii_digit())
        || !id.parse::<u64>().is_ok_and(|n| n > 0)
    {
        return false;
    }
    if query.is_empty() {
        return true;
    }
    let mut width = false;
    let mut height = false;
    query.len() <= 128
        && query.split('&').all(|field| match field.split_once('=') {
            Some(("imw", value)) if !width => {
                width = true;
                number(value).is_some_and(|n| n <= 1024)
            }
            Some(("imh", value)) if !height => {
                height = true;
                number(value).is_some_and(|n| n <= 1280)
            }
            _ => matches!(
                field,
                "" | "ima=fit"
                    | "impolicy=Letterbox"
                    | "imcolor=%23000000"
                    | "letterbox=true"
                    | "letterbox=false"
            ),
        })
        && width
}

/// Rechecked by the image loader, including when a URL comes from cache.
pub(crate) fn media_source(url: &str) -> Option<(&'static str, &str)> {
    if let Some(source) = community::media_source(url) {
        return Some(source);
    }
    let (host, _) = url.strip_prefix("https://")?.split_once('/')?;
    let path = &url[8 + host.len()..];
    if host == UGC {
        return (path.len() <= 224 && ugc_path(path)).then_some((UGC, path));
    }
    if path.len() > 1080
        || path.contains("..")
        || !path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_-.".contains(&c))
    {
        return None;
    }
    let cdn = host.strip_suffix(".steamstatic.com")?;
    let family = cdn
        .strip_suffix(".fastly")
        .or_else(|| cdn.strip_suffix(".akamai"))
        .or_else(|| cdn.strip_suffix(".cloudflare"))
        .unwrap_or(cdn);
    let source = match family {
        "shared" | "cdn" => {
            let (app, icon) = path
                .strip_prefix("/community_assets/images/apps/")
                .or_else(|| path.strip_prefix("/steamcommunity/images/apps/"))?
                .split_once('/')?;
            number(app)?;
            let (digest, ext) = icon.rsplit_once('.')?;
            if !hash(digest) || !matches!(ext, "jpg" | "png" | "webp") {
                return None;
            }
            "shared.fastly.steamstatic.com"
        }
        "avatars" => {
            let name = path.strip_prefix('/')?.strip_suffix(".jpg")?;
            if !hash(
                name.strip_suffix("_full")
                    .or_else(|| name.strip_suffix("_medium"))
                    .unwrap_or(name),
            ) {
                return None;
            }
            "avatars.fastly.steamstatic.com"
        }
        "community" if path.starts_with("/public/images/saliengame/") && path.ends_with(".png") => {
            "community.fastly.steamstatic.com"
        }
        "community" => {
            let (key, size) = path.strip_prefix("/economy/image/")?.split_once('/')?;
            if key.is_empty()
                || key.len() > 1024
                || !key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                || !matches!(
                    size,
                    "96fx96f" | "96fx96fdpx2x" | "80fx80f" | "80fx80fdpx2x"
                )
            {
                return None;
            }
            "community.fastly.steamstatic.com"
        }
        "store" => {
            number(
                path.strip_prefix("/public/images/loyalty/reactions/still/")?
                    .strip_suffix(".png")?,
            )?;
            "store.fastly.steamstatic.com"
        }
        _ => return None,
    };
    Some((source, path))
}

pub(super) fn picture(tag: &str) -> Option<String> {
    let src = attr(tag, "src");
    if src.len() > 1280 {
        return None;
    }
    // Prefer a supplied high-DPI rendition of the same inventory icon.
    if src.contains("/economy/image/") {
        let retina = attr(tag, "srcset").split(',').find_map(|candidate| {
            let url = candidate.trim().strip_suffix(" 2x")?;
            (url.strip_suffix("dpx2x")? == src).then_some(url)
        });
        if let Some(url) = retina.filter(|url| media_source(url).is_some()) {
            return Some(url.to_owned());
        }
    }
    let url = if src.starts_with("https://images.steamusercontent.com/") {
        decoded(src)
    } else {
        src.split('?').next()?.to_owned()
    };
    media_source(&url)?;
    Some(url)
}

fn has(tag: &str, class: &str) -> bool {
    attr(tag, "class")
        .split_ascii_whitespace()
        .any(|c| c == class)
}

fn kind(open: &str, body: &str, title: &str) -> Kind {
    use Kind::*;
    if has(open, "replay_showcase") {
        return Replay;
    }
    for tag in tags(body) {
        for class in attr(tag, "class").split_ascii_whitespace() {
            return match class {
                "screenshot_showcase" if has(open, "myvideos") => Video,
                "screenshot_showcase" if has(open, "myart") => {
                    if elements(body, "screenshot_showcase_primary").any(|(t, _)| has(t, "single"))
                    {
                        FeaturedArtwork
                    } else {
                        Artwork
                    }
                }
                "screenshot_showcase" => Screenshots,
                "achievement_showcase" => {
                    let name = title.to_lowercase();
                    if name.contains("редчайш")
                        || name.contains("rarest")
                        || elements(body, "showcase_achievement")
                            .next()
                            .is_some_and(|(t, _)| has(t, "first") && !has(t, "showcase_slot"))
                    {
                        RareAchievements
                    } else {
                        Achievements
                    }
                }
                "awards_showcase" => Award,
                "badge_showcase" => Badges,
                "trade_showcase" => Trades,
                "item_showcase" => Items,
                "gamecollector_showcase" => GameCollector,
                "showcase_achievementscompletionist_games" => Completionist,
                "customtext_showcase" => Text,
                "recommendation_showcase" => Review,
                "favoritegroup_showcase" => Group,
                "favoriteguide_showcase" => Guide,
                "myguide_showcase" => Guides,
                "myworkshop_showcase" => Workshop,
                // Steam wraps a single workshop favorite in the game template.
                "favoritegame_showcase" if inner(body, "workshop_showcase_item").is_some() => {
                    WorkshopCollection
                }
                "favoritegame_showcase" => FavoriteGame,
                "salien_showcase" => Salien,
                _ => continue,
            };
        }
    }
    Other
}

fn text(body: &str, class: &str, limit: usize) -> String {
    inner(body, class)
        .map(|s| plain(s, limit, " "))
        .unwrap_or_default()
}

// Emoticons can make up an entire custom title or text showcase. Retain
// Steam's :name: alt text without requesting the author's embedded resources.
pub(super) fn rich_text(body: &str, limit: usize, separator: &str) -> String {
    plain(&with_emoticons(body, limit), limit, separator)
}

fn custom_text(raw: &str) -> String {
    use super::editor::exhibits::MAX_VALUE_BYTES;

    // Keep profile line breaks, hide spoilers and discard embedded resources.
    // The form budget counts UTF-8 bytes, while profile_summary counts chars.
    let mut text = crate::article_data::profile_summary(
        &with_emoticons(raw, MAX_VALUE_BYTES),
        MAX_VALUE_BYTES,
    );
    if text.len() > MAX_VALUE_BYTES {
        text.truncate(text.floor_char_boundary(MAX_VALUE_BYTES - '…'.len_utf8()));
        text.push('…');
    }
    text
}

impl crate::Launcher {
    pub(crate) fn toggle_showcase_text(&mut self, owner: u64, index: usize) {
        let Some((visit, data)) = self.public_profile_visit() else {
            return;
        };
        if visit.friend != owner
            || !data
                .showcases
                .get(index)
                .is_some_and(|s| s.kind == Kind::Text)
        {
            return;
        }
        if let Some((_, _, profile)) = self.rt.decorations.cache.iter_mut().find(|r| r.0 == owner) {
            if !profile.expanded_text.remove(&index) {
                profile.expanded_text.insert(index);
            }
        }
    }
}

pub(super) fn with_emoticons(body: &str, limit: usize) -> std::borrow::Cow<'_, str> {
    let mut expanded = String::new();
    let mut rest = body;
    for tag in tags(body)
        .filter(|t| t.starts_with("<img") && has(t, "emoticon"))
        .take(limit)
    {
        let alt = attr(tag, "alt");
        if alt.len() > 96
            || !alt.starts_with(':')
            || !alt.ends_with(':')
            || alt.contains(['<', '>', '&'])
        {
            continue;
        }
        if let Some((before, after)) = rest.split_once(tag) {
            expanded.push_str(before);
            expanded.push_str(alt);
            rest = after;
        }
    }
    if expanded.is_empty() {
        return std::borrow::Cow::Borrowed(body);
    }
    expanded.push_str(rest);
    std::borrow::Cow::Owned(expanded)
}

pub(super) fn game_id(tag: &str) -> Option<u32> {
    if let Some(app) = number(attr(tag, "data-appid")) {
        return Some(app);
    }
    let href = attr(tag, "href");
    let tail = href
        .strip_prefix("https://steamcommunity.com/app/")
        .or_else(|| href.strip_prefix("https://store.steampowered.com/app/"))?;
    number(tail.split(['/', '?', '#']).next()?)
}

fn guide_id(open: &str, body: &str) -> Option<u64> {
    fn canonical(s: &str) -> Option<u64> {
        let id = s.parse::<u64>().ok()?;
        (id > 0 && id.to_string() == s).then_some(id)
    }
    let mut found = None;
    let mut linked = false;
    for tag in std::iter::once(open).chain(tags(body)) {
        let declared = attr(tag, "data-publishedfileid");
        if !declared.is_empty() {
            let id = canonical(declared)?;
            if found.replace(id).is_some_and(|prior| prior != id) {
                return None;
            }
        }
        let url = decoded(attr(tag, "href"));
        let Some(tail) = url
            .strip_prefix("https://steamcommunity.com/sharedfiles/filedetails/")
            .or_else(|| url.strip_prefix("/sharedfiles/filedetails/"))
        else {
            continue;
        };
        let query = tail.strip_prefix('?')?.split('#').next()?;
        let mut ids = query.split('&').filter_map(|s| s.strip_prefix("id="));
        let id = canonical(ids.next()?)?;
        if ids.next().is_some() || found.replace(id).is_some_and(|prior| prior != id) {
            return None;
        }
        linked = true;
    }
    found.filter(|_| linked)
}

fn item(kind: Kind, open: &str, body: &str) -> Option<Item> {
    use Kind::*;
    if has(open, "empty") || has(open, "private") {
        return None;
    }
    let mut row = Item::default();
    if matches!(kind, Guide | Guides) {
        row.guide = guide_id(open, body);
    }
    if matches!(kind, Items | Trades) {
        row.app = attr(open, "data-economy-item")
            .strip_prefix("classinfo/")
            .and_then(|path| number(path.split('/').next()?))
            .unwrap_or_default();
    }
    let mut alt = "";
    let mut hidden_cover = false;
    for tag in std::iter::once(open).chain(tags(body)) {
        hidden_cover |= has(tag, "app_has_adult_content");
        if row.app == 0 {
            row.app = game_id(tag).unwrap_or_default();
        }
        if row.image.is_empty() && tag.starts_with("<img") {
            if let Some(url) = picture(tag) {
                row.image = url;
                alt = attr(tag, "alt");
            }
        }
    }
    let image_app = row
        .image
        .split_once("/apps/")
        .or_else(|| row.image.split_once("/images/items/"))
        .and_then(|(_, path)| number(path.split('/').next()?));
    if row.app == 0 {
        row.app = image_app.unwrap_or_default();
    }
    if hidden_cover || image_app.is_some_and(|app| row.app != app) {
        row.image.clear();
        row.guide = None;
    }
    if row.app == 753 {
        row.app = 0;
    }
    match kind {
        Achievements | RareAchievements => {
            let tooltip = decoded(attr(open, "data-tooltip-html"));
            row.title = text(&tooltip, "achievement_tooltip_name", 160);
            row.detail = [
                text(&tooltip, "achievement_tooltip_percent", 90),
                text(&tooltip, "achievement_tooltip_desc", 260),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        }
        Badges | Award => {
            let tooltip = decoded(attr(open, "data-tooltip-html"));
            let value = plain(&tooltip, 240, "\n");
            let mut lines = value.lines();
            row.title = lines.next().unwrap_or_default().into();
            row.detail = if kind == Award {
                text(body, "showcase_award_count", 32)
            } else {
                lines.next().unwrap_or_default().into()
            };
        }
        Artwork | FeaturedArtwork | Screenshots | Video => {
            row.title = text(body, "screenshot_showcase_itemname", 160);
        }
        Completionist => row.detail = text(body, "num_achievements", 60),
        Replay => row.detail = text(body, "most_played_percent", 32),
        Group => {
            row.title = text(body, "favoritegroup_name", 120);
            // Steam puts the type on the line after the group link. Strip
            // the separator before plain() turns a leading dash into a bullet.
            if let Some(tail) = inner(body, "favoritegroup_namerow")
                .and_then(|row| row.split_once("</a>"))
                .and_then(|(_, tail)| tail.trim_start().strip_prefix('-'))
            {
                row.detail = plain(tail, 96, " ");
            }
        }
        Guides => {
            row.title = text(body, "guide_showcase_title", 160);
            row.detail = text(body, "guide_showcase_author", 120);
        }
        _ => {
            row.title = text(body, "showcase_item_detail_title", 160);
            row.detail = match kind {
                Review => text(body, "favorite_game_playtime", 90),
                Guide => text(body, "guide_showcase_appinfo", 120),
                WorkshopCollection => text(body, "workshop_showcase_app_details", 120),
                _ => String::new(),
            };
        }
    }
    if row.title.is_empty() {
        row.title = [attr(open, "data-tooltip-text"), attr(open, "title"), alt]
            .into_iter()
            .find(|s| !s.is_empty())
            .map(|s| plain(s, 160, " "))
            .unwrap_or_default();
    }
    (!row.image.is_empty() || !row.title.is_empty() || row.app != 0).then_some(row)
}

fn stats(kind: Kind, body: &str) -> Vec<(String, String)> {
    if kind == Kind::Replay {
        let mut stats = vec![(
            text(body, "big_stat", 32),
            text(body, "games_played_title", 80),
        )];
        for (_, stat) in elements(body, "stat_ctn").take(5) {
            let value = text(stat, "mid_stat", 32);
            let label = plain(stat, 112, " ")
                .trim_start_matches(value.as_str())
                .trim()
                .to_owned();
            stats.push((value, label));
        }
        stats.retain(|(v, l)| !v.is_empty() && !l.is_empty());
        return stats;
    }
    let screenshot = matches!(
        kind,
        Kind::Artwork | Kind::FeaturedArtwork | Kind::Screenshots | Kind::Video
    );
    elements(
        body,
        if screenshot {
            "screenshot_showcase_stat"
        } else {
            "showcase_stat"
        },
    )
    .take(6)
    .map(|(tag, stat)| {
        if screenshot {
            (plain(stat, 32, " "), plain(attr(tag, "title"), 80, " "))
        } else {
            (text(stat, "value", 32), text(stat, "label", 80))
        }
    })
    .filter(|(v, l)| !v.is_empty() && !l.is_empty())
    .collect()
}

fn section((open, section): (&str, &str)) -> Option<Showcase> {
    use Kind::*;
    let (header, heading) = elements(section, "profile_customization_header").next()?;
    let body = inner(section, "profile_customization_block")?;
    // Recent activity reuses profile_customization and has its own widget.
    if has(header, "profile_recentgame_header") || inner(body, "recent_games").is_some() {
        return None;
    }
    let mut title = rich_text(heading, 160, " ");
    let kind = kind(open, body, &title);
    if title.is_empty() {
        title = "Витрина".into();
    }
    let slot = match kind {
        Achievements | RareAchievements => "showcase_achievement",
        Replay => "most_played_app",
        _ => "showcase_slot",
    };
    let mut items: Vec<_> = elements(body, slot)
        .take(48)
        .filter_map(|(t, s)| item(kind, t, s))
        .collect();
    if matches!(kind, Artwork | Screenshots | Video) {
        let title = text(body, "screenshot_count", 24);
        if title.starts_with('+') && title.bytes().any(|c| c.is_ascii_digit()) {
            items.push(Item {
                title,
                ..Default::default()
            });
        }
    }
    let stats = stats(kind, body);
    let notes = match kind {
        Guide => inner(body, "guide_showcase_item_description"),
        Group => inner(body, "favoritegroup_description"),
        WorkshopCollection => inner(body, "workshop_showcase_item_description"),
        Other if items.is_empty() && stats.is_empty() => Some(body),
        _ => inner(body, "showcase_notes"),
    };
    let description = match (kind, notes) {
        (Text, Some(s)) => custom_text(s),
        (_, Some(s)) => rich_text(s, 2000, "\n"),
        (_, None) => String::new(),
    };
    if description.is_empty() && items.is_empty() && stats.is_empty() {
        return None;
    }
    Some(Showcase {
        kind,
        title,
        description,
        items,
        stats,
    })
}

pub(crate) fn parse(html: &str) -> Vec<Showcase> {
    if html.len() > 2 * 1024 * 1024 || community::private(html) {
        return Vec::new();
    }
    let area = inner(html, "profile_customization_area").unwrap_or(html);
    elements(area, "profile_customization")
        .take(48)
        .filter_map(section)
        .collect()
}

#[cfg(feature = "previews")]
pub(crate) fn preview() -> Vec<Showcase> {
    let game = |app, title: &str| Item {
        app,
        title: title.into(),
        ..Default::default()
    };
    let games = || {
        vec![
            game(1091500, "Cyberpunk 2077"),
            game(1145360, "Hades"),
            game(367520, "Hollow Knight"),
            game(1174180, "Red Dead Redemption 2"),
        ]
    };
    vec![
        Showcase {
            kind: Kind::FavoriteGame,
            title: "Любимая игра".into(),
            description: String::new(),
            items: vec![game(367520, "Hollow Knight")],
            stats: vec![("29 ч.".into(), "В игре".into()), ("25 / 63".into(), "Достижения".into())],
        },
        Showcase {
            kind: Kind::Screenshots,
            title: "Витрина скриншотов".into(),
            description: String::new(),
            items: games(),
            stats: Vec::new(),
        },
        Showcase {
            kind: Kind::Text,
            title: "Во что играю".into(),
            description: "В Халлоунесте осталось найти две личинки. Потом вернусь в Найт-Сити за снимками на рассвете.".into(),
            items: Vec::new(),
            stats: Vec::new(),
        },
        Showcase {
            kind: Kind::GameCollector,
            title: "Коллекционер игр".into(),
            description: String::new(),
            items: games(),
            stats: vec![("128".into(), "Игры".into())],
        },
        Showcase {
            kind: Kind::Review,
            title: "Витрина обзора".into(),
            description: "Захотелось ещё раз пройти Тартар, чтобы узнать, что скажет Ахиллес после возвращения.".into(),
            items: vec![game(1145360, "Hades")],
            stats: Vec::new(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "0123456789ABCDEF0123456789ABCDEF01234567";

    fn wrap(class: &str, title: &str, body: &str) -> String {
        format!(
            r#"<div data-panel="[]" class="profile_customization {class}">
            <div class="profile_customization_header ellipsis">{title}</div>
            <div class="profile_customization_block">{body}</div>
        </div>"#
        )
    }

    #[test]
    fn custom_text_preserves_long_lines_and_hides_spoilers_in_each_purchase() {
        let render = |text: &str| {
            wrap(
                "",
                "Своя информация",
                &format!("<div class='customtext_showcase'><div class='showcase_notes'>{text}</div></div>"),
            )
        };
        let long = "я".repeat(2001) + &"<br>\r\n".repeat(70) + "Финал";
        let hidden = "<span class='bb_spoiler'>секрет</span> [spoiler]ещё[/spoiler]";
        let rows = parse(&(render(&long) + &render(hidden)));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].description, long.replace("<br>\r\n", "\n"));
        assert_eq!(rows[1].description, "[спойлер] [спойлер]");
        let limit = crate::profile::editor::exhibits::MAX_VALUE_BYTES;
        let exact = "🙂".repeat(limit / 4);
        assert_eq!(custom_text(&exact), exact);
        let clipped = custom_text(&(exact + "X"));
        assert!(clipped.len() <= limit && clipped.ends_with('…'));
    }

    #[gpui::test]
    fn expanding_repeated_text_is_local_to_the_public_slot(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use std::time::Instant;
        let entity = cx.new(|cx| crate::Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |app, _| {
            let id = 0x0110_0001_ffff_fffe;
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(id);
            app.goto(crate::P::SteamProfile);
            let mut profile = crate::profile::Details::default();
            profile.public.visibility = community::Visibility::Public;
            let html = wrap(
                "",
                "Текст",
                "<div class='customtext_showcase'><div class='showcase_notes'>Текст</div></div>",
            );
            profile.showcases = parse(&html.repeat(2));
            app.rt
                .decorations
                .cache
                .push_front((id, Instant::now(), profile));
            app.toggle_showcase_text(id, 1);
            app.toggle_showcase_text(id, 0);
            app.toggle_showcase_text(id, 1);
            app.toggle_showcase_text(id - 1, 0);
            app.toggle_showcase_text(id, 2);
            assert_eq!(
                app.rt.decorations.cache[0].2.expanded_text,
                std::collections::HashSet::from([0])
            );
            app.rt.decorations.cache[0].2.public.visibility = community::Visibility::Private;
            app.toggle_showcase_text(id, 0);
            assert!(app.rt.decorations.cache[0].2.expanded_text.contains(&0));
        });
    }

    #[test]
    fn keeps_custom_titles_repeated_slots_and_order_excludes_activity_and_scripts() {
        let text = wrap(
            "",
            "Заметки &amp; планы",
            r#"<div class='customtext_showcase'><div class='showcase_content_bg showcase_notes'>Зима<br>Снег <img class="emoticon" alt=":snow:"><script>ignore()</script></div></div>"#,
        );
        let art = wrap(
            "myart",
            "Иллюстрация",
            &format!(
                r#"
            <div class="screenshot_showcase">
                <div class="screenshot_showcase_primary single showcase_slot">
                    <a class="ugc" data-appid="42"><img src="https://images.steamusercontent.com/ugc/9/{DIGEST}/?imw=630&amp;imh=354&amp;ima=fit"></a>
                    <div class="screenshot_showcase_itemname">Пейзаж</div>
                    <span class="screenshot_showcase_stat" title="Оценки"><img src="https://invalid.test/icon.png">8</span>
                </div>
            </div>"#
            ),
        );
        let recent = wrap("", "Активность", "<div class='recent_games'>Игра</div>");
        let rows = parse(&format!(
            "<script>{art}</script><!--{text}--><div class='profile_customization_area'>{text}{art}{recent}{text}</div>"
        ));
        assert_eq!(
            rows.iter().map(|s| s.kind).collect::<Vec<_>>(),
            [Kind::Text, Kind::FeaturedArtwork, Kind::Text]
        );
        assert_eq!(rows[0].title, "Заметки & планы");
        assert_eq!(rows[0].description, "Зима\nСнег :snow:");
        assert_eq!(rows[1].items[0].title, "Пейзаж");
        assert_eq!(rows[1].items[0].app, 42);
        assert!(rows[1].items[0].image.ends_with("?imw=630&imh=354&ima=fit"));
        assert_eq!(rows[1].stats, [("8".into(), "Оценки".into())]);
    }

    #[test]
    fn group_subtitle_and_gallery_counter_keep_their_steam_positions() {
        let group = wrap(
            "",
            "Любимая группа",
            &format!(
                r#"
            <div class="favoritegroup_showcase">
                <div class="favoritegroup_showcase_group showcase_slot">
                    <div class="favoritegroup_avatar"><img src="https://avatars.fastly.steamstatic.com/{DIGEST}_full.jpg"></div>
                    <div class="favoritegroup_namerow"><a class="favoritegroup_name">Test - Team</a>
                     - Открытая группа</div>
                </div>
            </div>"#
            ),
        );
        let gallery = wrap(
            "myart",
            "Иллюстрации",
            r#"
            <div class="screenshot_showcase">
                <div class="screenshot_showcase_primary showcase_slot"><div class="screenshot_showcase_itemname">Пейзаж</div></div>
                <a class="screenshot_showcase_smallscreenshot screenshot_count"><div class="screenshot_showcase_screenshot">+ 19</div></a>
            </div>"#,
        );
        let rows = parse(&format!("{group}{gallery}"));
        let group = &rows[0].items[0];
        assert_eq!(group.title, "Test - Team");
        assert_eq!(group.detail, "Открытая группа");
        assert!(group.image.ends_with("_full.jpg"));
        assert_eq!(rows[1].items[0].title, "Пейзаж");
        assert_eq!(rows[1].items[1].title, "+ 19");
        assert!(rows[1].items[1].image.is_empty());
    }

    #[test]
    fn respects_privacy_and_drops_incomplete_or_empty_blocks() {
        let row = wrap(
            "",
            "Описание",
            "<div class='customtext_showcase'><div class='showcase_notes'>скрыто</div></div>",
        );
        for marker in [
            "profile_private_info",
            "private_profile",
            "profile_private_info_message",
        ] {
            assert!(parse(&format!("<div class='{marker}'></div>{row}")).is_empty());
        }
        assert!(parse(row.trim_end_matches("</div>")).is_empty());
        assert!(parse(&wrap(
            "",
            "Предметы",
            "<div class='item_showcase'><div class='showcase_slot empty'>?</div></div>"
        ))
        .is_empty());
    }

    #[test]
    fn distinguishes_workshop_favorites_reviews_and_games_with_shared_templates() {
        let game = r#"<div class="favoritegame_showcase_game showcase_slot">
            <a href="https://steamcommunity.com/app/42"><img class="game_capsule" src="https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/42/capsule_184x69.jpg?t=7"></a>
            <div class="showcase_item_detail_title"><a>Игра</a></div>
            <a class="showcase_stat"><div class="value">23</div><div class="label">Часы</div></a></div>"#;
        let favorite = wrap(
            "",
            "Любимая игра",
            &format!("<div class='favoritegame_showcase'>{game}</div>"),
        );
        let favorite_mod = wrap(
            "",
            "Мастерская",
            r#"<div class="favoritegame_showcase">
            <div class="workshop_showcase_item showcase_slot">
                <a class="ugc" data-appid="42"></a>
                <div class="showcase_item_detail_title">Карта</div>
                <div class="workshop_showcase_item_description">Для двоих</div>
            </div></div>"#,
        );
        let review = wrap(
            "",
            "Обзор",
            &format!(
                "<div class='recommendation_showcase'>{game}<div class='showcase_notes'>Отлично!</div></div>"
            ),
        );
        let rows = parse(&format!("{favorite_mod}{favorite}{review}"));
        assert_eq!(rows[0].kind, Kind::WorkshopCollection);
        assert_eq!(rows[0].description, "Для двоих");
        assert_eq!(rows[1].kind, Kind::FavoriteGame);
        assert_eq!(rows[1].items[0].app, 42);
        assert_eq!(rows[1].items[0].title, "Игра");
        assert!(rows[1].items[0].image.ends_with("capsule_184x69.jpg"));
        assert_eq!(rows[1].stats, [("23".into(), "Часы".into())]);
        assert_eq!(rows[2].kind, Kind::Review);
        assert_eq!(rows[2].description, "Отлично!");
    }

    #[test]
    fn handles_noneditable_rare_achievements_and_literal_tooltip_breaks() {
        let rare = wrap(
            "",
            "Редчайшие",
            &format!(
                r#"<div class="achievement_showcase">
            <div class="showcase_achievement first rare" data-tooltip-html="&lt;div class=&quot;achievement_tooltip_name&quot;&gt;Рывок&lt;/div&gt;&lt;div class=&quot;achievement_tooltip_desc&quot;&gt;Финиш&lt;/div&gt;&lt;div class=&quot;achievement_tooltip_percent&quot;&gt;0,2%&lt;/div&gt;">
                <img src="https://shared.fastly.steamstatic.com/community_assets/images/apps/42/{DIGEST}.jpg">
            </div></div>"#
            ),
        );
        let badge = wrap(
            "",
            "Значки",
            r#"<div class="badge_showcase">
            <div class="showcase_slot showcase_badge" data-tooltip-html="Стаж<br>5 лет"></div></div>"#,
        );
        let rows = parse(&format!("{rare}{badge}"));
        assert_eq!(rows[0].kind, Kind::RareAchievements);
        let achievement = &rows[0].items[0];
        assert_eq!(achievement.app, 42);
        assert_eq!(achievement.title, "Рывок");
        assert_eq!(achievement.detail, "0,2% · Финиш");
        assert_eq!(rows[1].items[0].title, "Стаж");
        assert_eq!(rows[1].items[0].detail, "5 лет");
    }

    #[test]
    fn keeps_inventory_order_and_bounds_remote_input() {
        let icon = |key| {
            format!(
                r#"<div class='item_showcase_item showcase_slot' data-economy-item='classinfo/42/7/0'><img src="https://community.fastly.steamstatic.com/economy/image/{key}/96fx96f" srcset="https://community.fastly.steamstatic.com/economy/image/{key}/96fx96fdpx2x 2x"></div>"#
            )
        };
        let row = wrap(
            "",
            "Инвентарь",
            &format!(
                "<div class='item_showcase'>{}{}{}</div>",
                icon("b"),
                icon("a"),
                icon("b").repeat(60)
            ),
        );
        let rows = parse(&row.repeat(55));
        assert_eq!(rows.len(), 48);
        assert_eq!(rows[0].items.len(), 48);
        assert_eq!(rows[0].items[0].app, 42);
        assert!(rows[0].items[0].image.ends_with("/b/96fx96fdpx2x"));
        assert!(rows[0].items[1].image.contains("/a/"));
        assert!(parse(&"x".repeat(2 * 1024 * 1024 + 1)).is_empty());
    }

    #[test]
    fn replay_uses_public_capsules_and_keeps_percentages_with_the_right_game() {
        let replay = wrap(
            "replay_showcase",
            "Итоги года",
            r#"
            <div class="big_stat">10</div><div class="games_played_title">Игры</div>
            <div class="stat_ctn sessions"><div class="mid_stat high_num">32</div> Сессии</div>
            <div class="most_played_app"><img class="most_played_capsule" src=https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/42/library_600x900.jpg?t=4 />
            <div class="most_played_percent">70%</div></div>
            <div class="most_played_app"><img class="most_played_capsule" src=https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/7/library_600x900.jpg?t=2 />
            <div class="most_played_percent">20%</div></div>"#,
        );
        let rows = parse(&replay);
        assert!(rows[0].kind.is_game());
        assert_eq!(rows[0].kind, Kind::Replay);
        assert_eq!(
            rows[0].stats,
            [("10".into(), "Игры".into()), ("32".into(), "Сессии".into())]
        );
        assert_eq!(
            rows[0]
                .items
                .iter()
                .map(|g| (g.app, g.detail.as_str()))
                .collect::<Vec<_>>(),
            [(42, "70%"), (7, "20%")]
        );
    }

    #[test]
    fn game_gallery_excludes_mismatched_images_and_steam_restricted_covers() {
        let section = wrap(
            "",
            "Игры",
            r#"<div class='gamecollector_showcase'>
            <div class='showcase_slot'><a href='https://steamcommunity.com/app/42'>
            <img src='https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/7/header.jpg'></a></div>
            <div class='showcase_slot app_has_adult_content'><a href='https://steamcommunity.com/app/7'>
            <img src='https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/7/header.jpg'></a></div>
            </div>"#,
        );
        let rows = parse(&section);
        assert_eq!(rows[0].kind, Kind::GameCollector);
        assert_eq!(rows[0].items.len(), 2);
        assert!(rows[0].items.iter().all(|i| i.image.is_empty()));
    }

    #[test]
    fn media_loader_only_accepts_constrained_steam_sources() {
        let url = format!("https://images.steamusercontent.com/ugc/75/{DIGEST}/");
        let sized = format!(
            "{url}?imw=506&imh=240&ima=fit&impolicy=Letterbox&imcolor=%23000000&letterbox=true"
        );
        assert_eq!(media_source(&sized).unwrap().0, UGC);
        for invalid in [
            url.replace("https:", "http:"),
            url.replace(UGC, "images.steamusercontent.com@localhost"),
            url.replace(UGC, "images.steamusercontent.com.example"),
            url.replace("/75/", "/../"),
            url.replace(DIGEST, "hash"),
            format!("{url}?imw=10&redirect=other"),
            format!("{url}?imw=999999"),
            format!("{url}?imw=20&imw=400"),
            "https://community.fastly.steamstatic.com/economy/image/../../96fx96f".into(),
            "https://store.fastly.steamstatic.com/public/images/loyalty/reactions/still/a.png"
                .into(),
            "https://avatars.fastly.steamstatic.com/other.jpg".into(),
        ] {
            assert!(media_source(&invalid).is_none());
        }
    }
}

#[test]
fn guide_tiles_accept_only_a_single_matching_publication() {
    let a = r#"<a href="https://steamcommunity.com/sharedfiles/filedetails/?id=123">Путь</a>"#;
    assert_eq!(guide_id("", a), Some(123));
    assert_eq!(guide_id(r#"<div data-publishedfileid="124">"#, a), None);
    assert_eq!(
        guide_id("", &a.replace("?id=123", "?id=123&amp;id=456")),
        None
    );
    assert_eq!(
        guide_id(r#"<div data-publishedfileid="123">"#, a),
        Some(123)
    );
    assert_eq!(guide_id(&a.replace("?id=123", "?id=456"), a), None);
    assert_eq!(
        guide_id("", &a.replace("steamcommunity.com", "other.example")),
        None
    );
    assert_eq!(guide_id("", &a.replace("?id=123", "?id=123&id=432")), None);
    assert_eq!(guide_id("", &a.replace("?id=123", "?id=0")), None);
}
