//! Keep publisher icons separate from the artwork used as a display fallback.
use super::{custom, framed, render_bitmap, Art, Kind};
use crate::library::network::{browse_items, checked_art};
use gpui::{
    div, img, prelude::*, px, rgb, svg, App, Asset, ImageCacheError, Img, RenderImage, StyledImage,
    Window,
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, RwLock},
};

type Icons<K> = LazyLock<RwLock<HashMap<K, Arc<str>>>>;
static STEAM: Icons<u32> = LazyLock::new(Default::default);
static EPIC: Icons<String> = LazyLock::new(Default::default);

fn valid_hash(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|c| c.is_ascii_hexdigit())
}

pub(crate) fn remember_steam_icon(id: u32, hash: &str) {
    if id != 0 && valid_hash(hash) {
        STEAM.write().unwrap().insert(id, hash.into());
    }
}

pub(crate) const EPIC_ICON_TYPES: &[&str] = &["GameIcon", "ProductIcon", "Icon", "DieselGameIcon"];

pub(crate) fn remember_epic_icon(name: &str, url: &str) {
    if !name.is_empty()
        && name != "custom"
        && url.len() <= 2048
        && (url.starts_with("https://cdn1.epicgames.com/")
            || url.starts_with("https://cdn2.unrealengine.com/")
            || url.starts_with("https://media-cdn.epicgames.com/"))
    {
        EPIC.write().unwrap().insert(name.into(), url.into());
    }
}

fn square(path: &Path) -> Option<image::DynamicImage> {
    decode_icon(&super::local_bytes(path, ICON_LIMIT)?)
}

const ICON_LIMIT: usize = 4 * 1024 * 1024;

fn decode_icon(bytes: &[u8]) -> Option<image::DynamicImage> {
    if bytes.len() > ICON_LIMIT {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let bitmap = reader.decode().ok()?;
    if bitmap.width() != bitmap.height() || bitmap.width() < 16 {
        return None;
    }
    Some(if bitmap.width() > 96 {
        bitmap.thumbnail(96, 96)
    } else {
        bitmap
    })
}

fn local_steam(dir: &Path, hash: Option<&str>) -> Option<image::DynamicImage> {
    if let Some(hash) = hash {
        return square(&dir.join(format!("{hash}.jpg")));
    }
    // Steam stores community icons as <hash>.jpg beside the artwork subfolders.
    fs::read_dir(dir).ok()?.flatten().find_map(|file| {
        let path = file.path();
        let hash = path.file_name()?.to_str()?.strip_suffix(".jpg")?;
        if valid_hash(hash) {
            square(&path)
        } else {
            None
        }
    })
}

fn steam_jpeg(id: u32, hash: &str) -> Option<image::DynamicImage> {
    let url = format!(
        "https://shared.fastly.steamstatic.com/community_assets/images/apps/{id}/{hash}.jpg"
    );
    // Validate the cached bytes before accepting a hit. Metadata can keep
    // the same icon URL indefinitely, even after an interrupted cache write.
    checked_art(&url, decode_icon)
}

fn steam(id: u32, hash: Option<&str>) -> Option<image::DynamicImage> {
    static CACHE: LazyLock<PathBuf> =
        LazyLock::new(|| crate::native::steam_folder().join("appcache/librarycache"));
    let dir = CACHE.join(id.to_string());
    if let Some(icon) = local_steam(&dir, hash).or_else(|| hash.and_then(|h| steam_jpeg(id, h))) {
        return Some(icon);
    }
    // Games opened directly from search may have no prior catalog or CM metadata.
    let items = browse_items(&[id], "us");
    let row = items
        .iter()
        .find(|r| r["appid"].as_u64() == Some(u64::from(id)))?;
    let fresh = row["assets"]["community_icon"].as_str()?;
    if !valid_hash(fresh) || hash == Some(fresh) {
        return None;
    }
    steam_jpeg(id, fresh)
}

// Include the source in GPUI's cache key. Updated metadata must replace even a
// cached miss, and the same Steam app can appear under many different art keys.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Icon {
    Library(&'static str),
    Steam(u32, Option<Arc<str>>),
    Epic(Option<Arc<str>>),
}

impl Icon {
    pub(super) fn source(name: &'static str, id: u32) -> Self {
        if custom::is_custom(name) {
            Self::Library(name)
        } else if id != 0 {
            Self::Steam(id, STEAM.read().unwrap().get(&id).cloned())
        } else {
            Self::Epic(EPIC.read().unwrap().get(name).cloned())
        }
    }

    pub(super) fn decode(&self) -> <Self as Asset>::Output {
        match self {
            Self::Library(name) => custom::image(name),
            Self::Steam(id, hash) => steam(*id, hash.as_deref()),
            Self::Epic(url) => url.as_deref().and_then(|url| checked_art(url, decode_icon)),
        }
        .map(render_bitmap)
        .ok_or_else(|| ImageCacheError::Asset("game-icon".into()))
    }
}

impl Asset for Icon {
    type Source = Self;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        key: Self,
        _: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        async move { key.decode() }
    }
}

// Request the *same* GPUI asset as library cards. An absent Epic icon has
// no identity of its own (Epic(None)), so never cache a cover under that key.
// Wait for one image before trying the next, even when several rows share it.
fn artwork(
    name: &'static str,
    mut load: impl FnMut(super::Key) -> Option<<Art as Asset>::Output>,
) -> Option<<Art as Asset>::Output> {
    if name.is_empty() || name == "custom" {
        return None;
    }
    let slots = {
        let files = super::MEDIA.read().unwrap();
        let links = super::LINKS.read().unwrap();
        let files = files.get(name);
        let links = links.get(name);
        [0, 1].map(|i| {
            // Embedded titles (e.g. Alan Wake 2) have no registry entry.
            files.is_none() && links.is_none()
                || files.is_some_and(|p| p[i].is_some())
                || links.is_some_and(|p| !p[i].is_empty())
        })
    };
    for (available, kind) in slots.into_iter().zip([Kind::Cover, Kind::Small]) {
        if available {
            match load((name, kind)) {
                Some(Err(_)) => continue,
                result => return result,
            }
        }
    }
    None
}

pub(super) fn image(name: &'static str, id: u32, w: f32, h: f32, radius: f32) -> Img {
    let source = Icon::source(name, id);
    let placeholder = move || {
        div()
            .w(px(w))
            .h(px(h))
            .rounded(px(radius))
            .bg(rgb(0x303030))
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .path("icons/game.svg")
                    .size(px(w.min(h) * 0.7))
                    .text_color(rgb(0xc0c0c0)),
            )
            .into_any_element()
    };
    // These small repeated images have no element IDs. GPUI's delayed loading
    // view requires one, so show the same placeholder until use_asset redraws.
    let icon = img(move |win: &mut Window, cx: &mut App| {
        // A custom icon uses the same key as an Art preload, even on Steam.
        match &source {
            Icon::Library(_) => win.use_asset::<Art>(&(name, Kind::AppIcon(id)), cx),
            Icon::Steam(..) => win.use_asset::<Icon>(&source, cx),
            Icon::Epic(None) => artwork(name, |key| win.use_asset::<Art>(&key, cx)),
            Icon::Epic(Some(_)) => match win.use_asset::<Icon>(&source, cx) {
                Some(Err(_)) => artwork(name, |key| win.use_asset::<Art>(&key, cx)),
                result => result,
            },
        }
        .or_else(|| Some(Err(ImageCacheError::Asset("game-icon-pending".into()))))
    })
    .with_fallback(placeholder);
    let icon = framed(icon, w, h, radius);
    if custom::is_custom(name) {
        icon.object_fit(gpui::ObjectFit::Contain)
    } else {
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_prefers_the_community_jpeg_and_rekeys_when_metadata_arrives() {
        let id = 4_090_123_456;
        let data = br#""appinfo" { "common" {
            "name" "Game" "clienticon" "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            "icon" "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        } }"#;
        let app = steam_cm_protocol::pics::parse_app_info(id, data).unwrap();
        let hash = app.img_icon_url.unwrap();
        assert_eq!(hash, "a".repeat(40));
        let binary = b"\0appinfo\0\0common\0\x01name\0Game\0\x01clienticon\0windows\0\
                       \x01icon\0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\0\x08\x08";
        let app = steam_cm_protocol::pics::parse_app_info(id, binary).unwrap();
        assert_eq!(app.img_icon_url.as_deref(), Some(hash.as_str()));
        let pending = Icon::source("steam-title", id);
        for invalid in ["", "../not-an-icon", &"z".repeat(40)] {
            remember_steam_icon(id, invalid);
            assert!(pending == Icon::source("steam-title", id));
        }
        remember_steam_icon(id, &hash);
        assert!(pending != Icon::source("steam-title", id));
        assert!(Icon::source("steam-title", id) == Icon::source("release-title", id));
        let cached = Icon::source("steam-title", id);
        remember_steam_icon(id, &"c".repeat(40));
        assert!(cached != Icon::source("steam-title", id));
    }

    #[test]
    fn icon_cache_requires_a_decodable_square_before_accepting_a_hit() {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(128, 128)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let mut bytes = bytes.into_inner();
        assert!(decode_icon(&bytes[..16]).is_none());
        assert_eq!(decode_icon(&bytes).unwrap().width(), 96);
        bytes.resize(ICON_LIMIT + 1, 0);
        assert!(decode_icon(&bytes).is_none());
    }

    #[test]
    fn only_a_square_hash_file_is_a_local_icon() {
        let dir = tempfile::tempdir().unwrap();
        let hash = "a".repeat(40);
        let path = dir.path().join(format!("{hash}.jpg"));
        image::RgbImage::new(64, 64)
            .save(dir.path().join("hero.jpg"))
            .unwrap();
        image::RgbImage::new(128, 64).save(&path).unwrap();
        assert!(local_steam(dir.path(), None).is_none());
        image::RgbImage::new(32, 32).save(&path).unwrap();
        assert_eq!(local_steam(dir.path(), None).unwrap().width(), 32);
        assert!(local_steam(dir.path(), Some(&"b".repeat(40))).is_none());
    }

    #[test]
    fn missing_epic_icons_share_the_games_card_asset_not_each_others_image() {
        let fortnite = crate::art::remote(
            "epic-icon-fortnite-fixture".into(),
            ["portrait".into(), "landscape".into(), String::new()],
        );
        let mut requests = Vec::new();
        for game in [fortnite, "aw2"] {
            assert!(matches!(Icon::source(game, 0), Icon::Epic(None)));
            // A pending cover must not start a parallel banner download.
            assert!(artwork(game, |key| {
                requests.push(key);
                None
            })
            .is_none());
        }
        assert!(requests == [(fortnite, Kind::Cover), ("aw2", Kind::Cover)]);
        let cover = crate::art::decode(("aw2", Kind::Cover)).unwrap();
        let icon = artwork("aw2", |_| Some(Ok(cover.clone())))
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&cover, &icon));
    }

    #[test]
    fn icon_fallback_handles_a_failed_cover_and_a_local_banner_only() {
        let epic = crate::art::remote(
            "epic-icon-broken-cover".into(),
            ["portrait".into(), "landscape".into(), String::new()],
        );
        let local = crate::art::register(
            "files-icon-hero-only".into(),
            [None, Some("hero.png".into()), None],
        );
        let mut requests = Vec::new();
        for game in [epic, local, "custom", ""] {
            let _ = artwork(game, |key| {
                requests.push(key);
                Some(Err(ImageCacheError::Asset("missing".into())))
            });
        }
        let expected = [
            (epic, Kind::Cover),
            (epic, Kind::Small),
            (local, Kind::Small),
        ];
        assert!(requests == expected);
    }

    #[test]
    fn epic_never_uses_an_embedded_hero_or_untrusted_link() {
        assert!(crate::art::decode(("cs2", crate::art::Kind::AppIcon(0))).is_err());
        let name = "epic-icon-test";
        remember_epic_icon(name, "https://cdn1.epicgames.com.example.org/icon.png");
        assert!(matches!(Icon::source(name, 0), Icon::Epic(None)));
        remember_epic_icon(name, "https://cdn1.epicgames.com/game/icon.png");
        assert!(matches!(Icon::source(name, 0), Icon::Epic(Some(_))));
        assert!(matches!(Icon::source("custom", 0), Icon::Epic(None)));
    }

    #[test]
    #[ignore = "Live public Steam StoreBrowse and community icon CDN"]
    fn live_steam_app_icon() {
        // Dota 2's icon is missing from the old steamcommunity/public CDN path.
        let rows = browse_items(&[570, 730], "us");
        for id in [570, 730] {
            let row = rows.iter().find(|r| r["appid"] == id).unwrap();
            let hash = row["assets"]["community_icon"].as_str().unwrap();
            assert!(valid_hash(hash));
            assert!(matches!(Icon::source("", id), Icon::Steam(_, Some(h)) if &*h == hash));
            let icon = steam_jpeg(id, hash).unwrap();
            assert_eq!(icon.width(), icon.height());
        }
    }
}
