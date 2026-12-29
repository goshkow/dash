//! Public Steam Community fallbacks for missing equipped-item data.
use dash_cm::wardrobe::{Artwork, Slot};
use serde_json::Value;

#[derive(Debug, Default)]
pub(crate) struct Cosmetics {
    pub theme: String,
    pub accent: Option<u32>,
    pub panel: Option<u32>,
    pub panel_alpha: Option<u8>,
    pub backdrop: Artwork,
    pub mini: Artwork,
    pub animated_avatar: Artwork,
    pub frame: Artwork,
    pub avatar: String,
}

pub(crate) fn merge(primary: Artwork, fallback: Artwork) -> Artwork {
    // A single PNG from the API may just be a placeholder. Preserve the
    // explicit motion source from Steam's <picture> when it supplies the pair.
    let prefer_fallback = primary.poster == primary.animation
        && fallback.animation.is_some()
        && (fallback.animation != fallback.poster
            || fallback
                .animation
                .as_deref()
                .is_some_and(|url| url.to_ascii_lowercase().ends_with(".gif")));
    Artwork {
        poster: primary.poster.or(fallback.poster),
        animation: if prefer_fallback {
            fallback.animation
        } else {
            primary.animation.or(fallback.animation)
        },
        movies: if primary.movies.is_empty() {
            fallback.movies
        } else {
            primary.movies
        },
    }
}

// Keep names in sync with Steam Community's profilev2.css. Each tuple is a
// gradient accent, --gradient-background RGB and its opacity in bytes.
pub(super) fn palette(theme: &str) -> Option<(u32, u32, u8)> {
    Some(match theme {
        "DefaultTheme" => (0x32ffc1, 0x222330, 237),
        "CosmicTheme" => (0xf846b4, 0x2e0d24, 237),
        "SummerTheme" => (0xfcc510, 0x331b10, 237),
        "MidnightTheme" => (0x0c55f1, 0x0a0e20, 237),
        "DarkModeTheme" => (0x505050, 0x181818, 237),
        "SteelTheme" => (0x567886, 0x292e33, 237),
        "PinkTealTheme" => (0x891e43, 0x00ffff, 38),
        "MutedRedTheme" => (0xa33535, 0x601102, 77),
        "SteamGreenTheme" => (0x5c6f2d, 0x353a27, 255),
        "BlueRedTheme" => (0x0ce6f1, 0x0a1920, 77),
        "GoldBurgundyTheme" => (0xfddb33, 0x271b10, 128),
        "VibrantBlueTheme" => (0x008ada, 0x020304, 138),
        "GoldenProfileDebutTheme" => (0xd5ac51, 0x3d2f14, 153),
        "WinterProfile2020Theme" => (0x7770a9, 0x34526f, 136),
        "GoldenWeekProfile2021Theme" => (0x389bb0, 0x134061, 170),
        "Summer2021Theme" => (0xee3b57, 0x000000, 204),
        "MutedBlueTheme" => (0x737d96, 0x212733, 140),
        "GoldTheme" => (0xc5a44f, 0x745d2c, 163),
        "BurntOrangeTheme" => (0x884208, 0x2f1806, 166),
        "FlatGreyTheme" => (0x696e71, 0x3b3e41, 255),
        "PurpleTheme" => (0x603689, 0x200243, 128),
        "GreenSlimeTheme" => (0xfef99c, 0x233a1a, 148),
        "GhostTheme" => (0x7e7e7e, 0x5d7b89, 82),
        "ColorNightmareTheme" => (0x3ab7b4, 0x000000, 128),
        "MurugiahTheme" => (0x0ba0e8, 0x544b9e, 255),
        "Winter2021Theme" => (0x9dccc7, 0x164d51, 224),
        "Lunar2022Theme" => (0xef410c, 0x3a2c7a, 212),
        "SteamDeckTheme" => (0x9501a9, 0, 0),
        "Steam3000Theme" => (0xe7c434, 0, 0),
        _ => return None,
    })
}

fn color(value: &str) -> Option<(u32, u8)> {
    let value = value.trim();
    if value == "transparent" {
        return Some((0, 0));
    }
    if let Some(hex) = value.strip_prefix('#') {
        let n = u32::from_str_radix(hex, 16).ok()?;
        return match hex.len() {
            6 => Some((n, 255)),
            8 => Some((n >> 8, n as u8)),
            _ => None,
        };
    }
    let rgb = value
        .strip_prefix("rgb(")
        .or_else(|| value.strip_prefix("rgba("))?;
    let mut parts = rgb
        .strip_suffix(')')?
        .split([',', '/', ' ', '\t'])
        .filter(|p| !p.is_empty());
    let mut rgb = 0u32;
    for _ in 0..3 {
        rgb = (rgb << 8) | u32::from(parts.next()?.parse::<u8>().ok()?);
    }
    let alpha = match parts.next() {
        None => 1.0,
        Some(s) if s.ends_with('%') => s.strip_suffix('%')?.parse::<f32>().ok()? / 100.0,
        Some(s) => s.parse::<f32>().ok()?,
    };
    (parts.next().is_none() && (0.0..=1.0).contains(&alpha))
        .then_some((rgb, (alpha * 255.0).round() as u8))
}

fn theme(result: &mut Cosmetics, html: &str, classes: &str) {
    let Some(name) = classes.split_ascii_whitespace().find(|s| {
        s.ends_with("Theme") && s.len() <= 64 && s.bytes().all(|c| c.is_ascii_alphanumeric())
    }) else {
        return;
    };
    result.theme = name.to_owned();
    if let Some((accent, panel, opacity)) = palette(name) {
        result.accent = Some(accent);
        result.panel = Some(panel);
        result.panel_alpha = Some(opacity);
    } else if name == "GameProfileTheme" {
        // Game-specific themes define their variables inline. Only consume
        // numeric colors in the one profile rule, never URLs or other CSS.
        let Some((css, _)) = html
            .split_once("body.GameProfileTheme")
            .and_then(|(_, s)| s.trim_start().strip_prefix('{'))
            .and_then(|s| s.split_once('}'))
            .filter(|(css, _)| css.len() <= 4096)
        else {
            return;
        };
        let property = |key| {
            css.split(';').find_map(|rule| {
                let (k, v) = rule.split_once(':')?;
                if k.trim() == key {
                    color(v)
                } else {
                    None
                }
            })
        };
        if let Some((panel, alpha)) = property("--gradient-background") {
            result.panel = Some(panel);
            result.panel_alpha = Some(alpha);
        }
        result.accent = [
            "--gradient-right",
            "--gradient-left",
            "--color-showcase-header",
            "--btn-outline",
        ]
        .into_iter()
        .filter_map(property)
        .find(|(_, a)| *a > 0)
        .map(|p| p.0);
    }
}

// The HTML and mini-profile JSON use different Steam CDN aliases. Return
// relative item paths so Artwork::from_paths validates all filenames, types
// and app IDs and selects one of the launcher's known media origins.
fn steam_path(url: &str) -> Option<(&str, &str)> {
    if url.len() > 512 {
        return None;
    }
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    let host = host.strip_suffix(".steamstatic.com")?;
    let kind = host
        .strip_suffix(".fastly")
        .or_else(|| host.strip_suffix(".akamai"))
        .or_else(|| host.strip_suffix(".cloudflare"))
        .unwrap_or(host);
    Some((kind, path))
}

fn item(url: &str) -> &str {
    let Some(("shared" | "cdn", path)) = steam_path(url) else {
        return "";
    };
    path.strip_prefix("community_assets/images/")
        .or_else(|| path.strip_prefix("steamcommunity/public/images/"))
        .or_else(|| path.strip_prefix("steamcommunity/images/"))
        .unwrap_or_default()
}

fn avatar(url: &str) -> String {
    if let Some(("avatars", path)) = steam_path(url) {
        if let Some((name, "jpg" | "png" | "jpeg" | "webp")) = path.rsplit_once('.') {
            if !name.is_empty()
                && name.len() <= 96
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return url.to_owned();
            }
        }
    }
    String::new()
}

fn art(slot: Slot, still: &str, motion: &str, mp4: &str, webm: &str) -> Artwork {
    // Normalize explicit HTML sources to the same order as equipped items.
    let (small, large) = if slot.is_background() {
        (still, motion)
    } else {
        (motion, still)
    };
    Artwork::from_paths(
        slot,
        item(small),
        item(large),
        [item(mp4), ""],
        [item(webm), ""],
    )
}

// Only inspect Steam's opening tags in the profile header. The paired slice
// points just after the matched tag, so nested frames never absorb the avatar.
fn tags(mut html: &str) -> impl Iterator<Item = (&str, &str)> {
    std::iter::from_fn(move || {
        let (chunk, tail) = html.split_once('>')?;
        html = tail;
        Some((chunk.rsplit_once('<').map_or("", |v| v.1), tail))
    })
}

fn attr<'a>(tag: &'a str, key: &str) -> &'a str {
    let Some(rest) = tag.match_indices(key).find_map(|(offset, _)| {
        tag[..offset]
            .ends_with(char::is_whitespace)
            .then_some(&tag[offset + key.len()..])
    }) else {
        return "";
    };
    let Some(quote @ ('"' | '\'')) = rest.chars().next() else {
        return "";
    };
    rest[1..].split_once(quote).map_or("", |v| v.0)
}

fn div<'a>(html: &'a str, class: &str) -> Option<(&'a str, &'a str)> {
    tags(html).find(|(tag, _)| {
        tag.starts_with("div ")
            && attr(tag, "class=")
                .split_ascii_whitespace()
                .any(|s| s == class)
    })
}

fn background(html: &str) -> Artwork {
    let Some((page, rest)) = div(html, "profile_page") else {
        return Artwork::default();
    };
    let mut poster = attr(page, "style=")
        .split_once("background-image:")
        .and_then(|(_, s)| s.trim_start().strip_prefix("url("))
        .and_then(|s| s.split_once(')'))
        .map_or("", |(s, _)| s.trim().trim_matches(['\'', '"']));
    let (mut mp4, mut webm) = ("", "");
    if let Some((_, bg)) = div(rest, "profile_animated_background") {
        let video = bg.split("</video>").next().unwrap_or_default();
        for (tag, _) in tags(video).take(8) {
            if tag.starts_with("video ") && !attr(tag, "poster=").is_empty() {
                poster = attr(tag, "poster=");
            }
            if tag.starts_with("source ") || tag.starts_with("video ") {
                let src = attr(tag, "src=");
                if src.ends_with(".mp4") {
                    mp4 = src;
                }
                if src.ends_with(".webm") {
                    webm = src;
                }
            }
        }
    }
    art(Slot::Background, poster, "", mp4, webm)
}

fn picture(html: &str) -> (&str, &str) {
    let (mut still, mut motion) = ("", "");
    for (tag, _) in tags(html).take(16) {
        if tag.starts_with("source ") || tag.starts_with("img ") {
            let src = attr(tag, "srcset=")
                .split_ascii_whitespace()
                .next()
                .unwrap_or_else(|| attr(tag, "src="));
            if src.is_empty() {
                continue;
            }
            let media = attr(tag, "media=");
            if media.contains("prefers-reduced-motion") && !media.contains("no-preference") {
                still = src;
            } else if motion.is_empty() {
                motion = src;
            } else if tag.starts_with("img ") && still.is_empty() && src != motion {
                // <img> is the fallback for <source>, not an override.
                still = src;
            }
        }
    }
    (still, motion)
}

pub(crate) fn parse(html: &str) -> Cosmetics {
    let mut result = Cosmetics::default();
    if html.len() > 2 * 1024 * 1024 {
        return result;
    }
    let header = html
        .split("class=\"profile_content")
        .next()
        .unwrap_or_default();
    let (before, owner) = header
        .split_once("class=\"profile_header_content")
        .unwrap_or((header, ""));
    if let Some((body, _)) = tags(before).find(|(tag, _)| tag.starts_with("body ")) {
        let classes = attr(body, "class=");
        if classes
            .split_ascii_whitespace()
            .any(|c| c == "private_profile")
        {
            return result;
        }
        theme(&mut result, before, classes);
    }
    result.backdrop = background(before);
    let Some((_, photo)) = div(owner, "playerAvatarAutoSizeInner") else {
        return result;
    };
    let Some((first, rest)) = photo.split_once("</div>") else {
        return result;
    };
    let avatar_html = if let Some((_, frame)) = div(first, "profile_avatar_frame") {
        let (still, motion) = picture(frame);
        result.frame = art(Slot::Frame, still, motion, "", "");
        rest.split_once("</div>").map_or("", |p| p.0)
    } else {
        first
    };
    let (still, motion) = picture(avatar_html);
    result.avatar = avatar(if still.is_empty() { motion } else { still });
    result.animated_avatar = art(Slot::Avatar, still, motion, "", "");
    result
}

/// The public /miniprofile/<accountid>/json/ response has its own background.
pub(crate) fn mini(bytes: &[u8]) -> Cosmetics {
    if bytes.len() > 64 * 1024 {
        return Cosmetics::default();
    }
    let Ok(data) = serde_json::from_slice::<Value>(bytes) else {
        return Cosmetics::default();
    };
    let bg = &data["profile_background"];
    let field = |key: &str| data[key].as_str().unwrap_or_default();
    let source = |key: &str| bg[key].as_str().unwrap_or_default();
    Cosmetics {
        mini: art(
            Slot::MiniProfile,
            bg.as_str().unwrap_or_else(|| source("image/jpeg")),
            "",
            source("video/mp4"),
            source("video/webm"),
        ),
        animated_avatar: art(Slot::Avatar, "", field("animated_avatar"), "", ""),
        frame: art(Slot::Frame, "", field("avatar_frame"), "", ""),
        avatar: avatar(field("avatar_url")),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CDN: &str = "https://shared.fastly.steamstatic.com/community_assets/images/items/42";

    #[test]
    fn static_img_fallback_does_not_replace_the_animated_picture_sources() {
        let html = format!(
            r#"<div class="profile_header_content"><div class="playerAvatarAutoSizeInner">
            <div class="profile_avatar_frame"><picture>
            <source media="(prefers-reduced-motion: no-preference)" srcset="{CDN}/loop.png">
            <img src="{CDN}/still.png"></picture></div>
            <picture><source srcset="{CDN}/avatar.gif 1x">
            <img src="{CDN}/poster.jpg"></picture></div></div>"#
        );
        let result = parse(&html);
        let frame = merge(
            art(Slot::Frame, &format!("{CDN}/still.png"), "", "", ""),
            result.frame,
        );
        assert_eq!(frame.animation.unwrap(), format!("{CDN}/loop.png"));
        assert_eq!(frame.poster.unwrap(), format!("{CDN}/still.png"));
        assert_eq!(
            result.animated_avatar.animation.unwrap(),
            format!("{CDN}/avatar.gif")
        );
        assert_eq!(
            result.animated_avatar.poster.unwrap(),
            format!("{CDN}/poster.jpg")
        );
    }

    #[test]
    fn public_header_separates_frame_avatar_and_movies() {
        let html = format!(
            r#"<body class="flat_page profile_page MidnightTheme responsive_page">
            <div class="no_header profile_page has_profile_background">
            <div class="profile_animated_background">
            <video playsinline autoplay muted loop poster="{CDN}/cover.jpg">
            <source src="{CDN}/bg.webm" type="video/webm">
            <source src="{CDN}/bg.mp4" type="video/mp4"></video></div>
            <div class="profile_header_content"><div class="playerAvatarAutoSizeInner">
            <div class="profile_avatar_frame"><picture>
            <source media="(prefers-reduced-motion: reduce)" srcset="{CDN}/still.png"></source>
            <source srcset="{CDN}/loop.png"></source><img src="{CDN}/loop.png"></picture></div>
            <picture><source media="(prefers-reduced-motion: reduce)" srcset="{CDN}/photo.jpg"></source>
            <img srcset="{CDN}/avatar.gif"></picture></div></div>
            <div class="profile_content"><img src="{CDN}/other.gif"></div>"#
        );
        let result = parse(&html);
        assert_eq!(result.theme, "MidnightTheme");
        assert_eq!(result.panel, Some(0x0a0e20));
        assert_eq!(result.backdrop.poster.unwrap(), format!("{CDN}/cover.jpg"));
        assert_eq!(
            result.backdrop.movies,
            [format!("{CDN}/bg.mp4"), format!("{CDN}/bg.webm")]
        );
        assert_eq!(result.frame.poster.unwrap(), format!("{CDN}/still.png"));
        assert_eq!(result.frame.animation.unwrap(), format!("{CDN}/loop.png"));
        assert_eq!(
            result.animated_avatar.poster.unwrap(),
            format!("{CDN}/photo.jpg")
        );
        assert_eq!(
            result.animated_avatar.animation.unwrap(),
            format!("{CDN}/avatar.gif")
        );
        assert!(result.avatar.is_empty());
        assert_eq!(result.mini, Artwork::default());
    }

    #[test]
    fn game_theme_and_static_profile_use_only_owner_markup() {
        let result = parse(
            r##"<body class="profile_page GameProfileTheme">
            <style>body.GameProfileTheme {
              --gradient-background: rgba(15, 42, 63, 0.5);
              --gradient-right: transparent; --gradient-left: #123abc88;
            }</style><div class="no_header profile_page"
            style="background-image: url( 'https://cdn.akamai.steamstatic.com/steamcommunity/public/images/items/42/cover.jpg' );">
            <div class="profile_header_content"><div class="playerAvatarAutoSizeInner">
            <source srcset="https://avatars.fastly.steamstatic.com/a.jpg"></div></div>
            <div class="profile_content"><div class="profile_avatar_frame">
            <img src="https://shared.fastly.steamstatic.com/community_assets/images/items/42/other.png"></div>"##,
        );
        assert_eq!(result.panel, Some(0x0f2a3f));
        assert_eq!(result.panel_alpha, Some(128));
        assert_eq!(result.accent, Some(0x123abc));
        assert_eq!(result.backdrop.poster.unwrap(), format!("{CDN}/cover.jpg"));
        assert_eq!(
            result.avatar,
            "https://avatars.fastly.steamstatic.com/a.jpg"
        );
        assert_eq!(result.frame, Artwork::default());
    }

    #[test]
    fn mini_background_is_distinct_and_supplements_only_absent_fields() {
        let json = format!(
            r#"{{
            "profile_background":{{"video/webm":"{CDN}/mini.webm"}},
            "avatar_frame":"{CDN}/loop.png",
            "animated_avatar":"{CDN}/avatar.gif"
        }}"#
        );
        let result = mini(json.as_bytes());
        assert_eq!(result.backdrop, Artwork::default());
        assert_eq!(result.mini.movies, [format!("{CDN}/mini.webm")]);
        assert_eq!(result.frame.animation.unwrap(), format!("{CDN}/loop.png"));
        let primary = Artwork {
            poster: Some(format!("{CDN}/still.jpg")),
            ..Default::default()
        };
        let merged = merge(primary, result.animated_avatar);
        assert_eq!(merged.poster.unwrap(), format!("{CDN}/still.jpg"));
        assert_eq!(merged.animation.unwrap(), format!("{CDN}/avatar.gif"));
    }

    #[test]
    fn rejects_private_or_untrusted_sources_and_malformed_input() {
        let private = format!(
            r#"<body class="profile_page private_profile CosmicTheme">
            <div class="no_header profile_page" style="background-image: url('{CDN}/cover.jpg')">"#
        );
        assert_eq!(parse(&private).backdrop, Artwork::default());
        assert!(parse(&private).theme.is_empty());
        let json = format!(
            r#"{{
            "avatar_url":"https://avatars.steamstatic.com/../file.jpg",
            "profile_background":{{"video/mp4":"{CDN}/../../other.mp4"}},
            "animated_avatar":"{CDN}/not.gif?url=untrusted",
            "avatar_frame":"https://shared.fastly.steamstatic.com.invalid/community_assets/images/items/42/evil.png"
        }}"#
        );
        let result = mini(json.as_bytes());
        assert!(result.avatar.is_empty());
        assert_eq!(result.mini, Artwork::default());
        assert_eq!(result.animated_avatar, Artwork::default());
        assert_eq!(result.frame, Artwork::default());
        assert_eq!(mini(b"{").mini, Artwork::default());
        assert!(parse(&"я".repeat(1_100_000)).theme.is_empty());
        assert_eq!(color("rgb(1 2 3 / 10%)"), Some((0x010203, 26)));
        assert_eq!(color("rgba(999,0,0,nan)"), None);
    }
}
