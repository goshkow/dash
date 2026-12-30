use gpui::{
    img, prelude::*, px, App, Asset, AssetSource, ImageCacheError, Img, ObjectFit, RenderImage,
    SharedString, StyledImage, Window,
};
use rust_embed::RustEmbed;
use std::{borrow::Cow, sync::Arc};

mod app_icons;
mod banners;
mod custom;
mod disk;
mod invites;
pub(crate) mod local_icons;
pub(crate) use app_icons::{remember_epic_icon, remember_steam_icon, EPIC_ICON_TYPES};
use banners::external_art;
pub(crate) use custom::{evict_custom, register_custom};
pub(crate) use disk::cached_badge;
pub(crate) use invites::invite_picture;

#[derive(RustEmbed)]
#[folder = "assets/"]
pub struct Files;
impl AssetSource for Files {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(Self::get(path).map(|file| file.data))
    }
    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Self::iter()
            .filter(|p| p.starts_with(path))
            .map(|p| p.to_string().into())
            .collect())
    }
}

#[derive(Copy, Clone, Hash, PartialEq, Eq)]
pub enum Kind {
    Cover,
    Hero,
    Soft,
    Ambient,
    MistLogo,
    News(u8),
    Logo,
    AppIcon(u32),
    Face,
    Small,
    Feature,
}
pub struct Art;
type LocalFiles = [Option<std::path::PathBuf>; 3];
type Remote = [Vec<String>; 3];
static LINKS: std::sync::LazyLock<
    std::sync::RwLock<std::collections::HashMap<&'static str, Remote>>,
> = std::sync::LazyLock::new(Default::default);
pub fn remote(key: String, urls: [String; 3]) -> &'static str {
    remote_choices(
        key,
        urls.map(|s| if s.is_empty() { Vec::new() } else { vec![s] }),
    )
}

pub(crate) fn remote_choices(key: String, urls: Remote) -> &'static str {
    let id = register(key, Default::default());
    // Library and store use distinct identities, but StoreBrowse already sent
    // the hashed filenames. Share those URLs before trying legacy CDN paths.
    let target = id
        .strip_prefix("pick-")
        .or_else(|| id.strip_prefix("release-"))
        .and_then(|v| v.parse::<u32>().ok())
        .map(|app| register(format!("steam-{app}"), Default::default()));
    let mut links = LINKS.write().unwrap();
    if let Some(target) = target {
        let existing = links.entry(target).or_default();
        for (i, choices) in urls.iter().enumerate() {
            if !choices.is_empty() {
                existing[i].clone_from(choices);
            }
        }
    }
    links.insert(id, urls);
    id
}
pub(crate) fn complete_epic(key: &'static str, urls: [&str; 3]) {
    if let Some(slots) = LINKS.write().unwrap().get_mut(key) {
        for (slot, url) in slots.iter_mut().zip(urls) {
            if !url.is_empty() && !slot.iter().any(|old| old == url) {
                slot.truncate(1);
                slot.push(url.to_owned());
            }
        }
    }
}
static MEDIA: std::sync::LazyLock<
    std::sync::RwLock<std::collections::HashMap<&'static str, LocalFiles>>,
> = std::sync::LazyLock::new(Default::default);
pub fn register(key: String, pics: LocalFiles) -> &'static str {
    let mut store = MEDIA.write().unwrap();
    if let Some((id, _)) = store.get_key_value(key.as_str()) {
        let id = *id;
        if pics.iter().any(Option::is_some) {
            if let Some(existing) = store.get_mut(id) {
                for (slot, file) in existing.iter_mut().zip(pics) {
                    if file.is_some() {
                        *slot = file;
                    }
                }
            }
        }
        return id;
    }
    let id: &'static str = key.leak();
    store.insert(id, pics);
    id
}
fn local_files(name: &str) -> Option<LocalFiles> {
    MEDIA.read().unwrap().get(name).cloned()
}
// Hover preloads must never trigger a download.
pub fn local_banner(key: &str) -> bool {
    key != "custom"
        && MEDIA
            .read()
            .unwrap()
            .get(key)
            .is_none_or(|slots| slots[1].is_some() && slots[2].is_some())
}

pub fn has_logo(key: &str) -> bool {
    if key.starts_with("steam-") || key.starts_with("release-") || key.starts_with("pick-") {
        return true;
    }
    key != "custom"
        && (MEDIA
            .read()
            .unwrap()
            .get(key)
            .is_none_or(|p| p[2].is_some())
            || LINKS
                .read()
                .unwrap()
                .get(key)
                .is_some_and(|p| !p[2].is_empty()))
}
type Key = (&'static str, Kind);

// Retain just the keys of cached art. GPUI's get_asset starts a load on a miss,
// and its non-fetching has_asset is only available to tests.
#[derive(Default)]
struct RequestedArt(std::collections::HashSet<Key>);
impl gpui::Global for RequestedArt {}

fn tray_discardable((_, kind): Key) -> bool {
    !matches!(kind, Kind::AppIcon(_) | Kind::Face)
}

fn remove_matching_art(cx: &mut App, remove: impl Fn(Key, &App) -> bool) {
    if cx.try_global::<RequestedArt>().is_none() {
        return;
    }
    let mut keys = std::mem::take(&mut cx.global_mut::<RequestedArt>().0);
    keys.retain(|&key| {
        if !remove(key, cx) {
            return true;
        }
        cx.remove_asset::<Art>(&key);
        false
    });
    if keys.len() < keys.capacity() / 4 {
        keys.shrink_to_fit();
    }
    cx.global_mut::<RequestedArt>().0 = keys;
}

pub(crate) fn release_tray_art(active: std::collections::HashSet<&'static str>, cx: &mut App) {
    invites::protect_games(active, cx);
    remove_matching_art(cx, |key, cx| tray_discardable(key) && !invites::protected(key, cx));
}

impl Asset for Art {
    type Source = Key;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;
    // GPUI calls the loader on its background executor once per key.
    fn load(
        key: Key,
        cx: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        // Custom icons include the store ID. Keep their exact variants for
        // evict_custom even when they're shared with the overlay or chat.
        if tray_discardable(key) || custom::is_custom(key.0) {
            cx.default_global::<RequestedArt>().0.insert(key);
        }
        async move { decode(key) }
    }
}
pub(crate) const ART_LIMIT: usize = 32 * 1024 * 1024;

// Steam caches and sidecar images next to an executable can change during
// a load. Check the opened file and cap the read even if it grows.
pub(crate) fn local_bytes(path: &std::path::Path, limit: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let size = meta.len();
    if !meta.is_file() || size == 0 || size > limit as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(size + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == size).then_some(bytes)
}

// Steam stores editorial art in AVIF. Decode on the asset worker with a
// per-picture budget, independent of optional Windows codec installations.
fn decode_asset(buf: &[u8]) -> image::ImageResult<image::DynamicImage> {
    if !matches!(buf.get(4..12), Some(b"ftypavif" | b"ftypavis")) {
        return image::load_from_memory(buf);
    }
    let invalid = || image::ImageError::IoError(std::io::ErrorKind::InvalidData.into());
    let config = av1oxide::avif::AvifDecodeConfig {
        n_threads: 1,
        max_pixels: 12_000_000,
        allocation_limit: Some(128 * 1024 * 1024),
        ..Default::default()
    };
    let frame = av1oxide::avif::decode_with(buf, &config)
        .and_then(|frame| frame.to_rgba8())
        .map_err(|_| invalid())?;
    image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels)
        .map(image::DynamicImage::ImageRgba8)
        .ok_or_else(invalid)
}

#[test]
fn rejects_partial_editorial_image() {
    assert!(decode_asset(b"xxxxftypavif").is_err());
}

#[test]
#[ignore = "public Steam developer artwork"]
fn live_editorial_avif() {
    let path=crate::library::network::image_cache("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/1091500/extras/2e005843527d8e0e58ab07f13576d2cc.avif").unwrap();
    let bitmap = decode_asset(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!((bitmap.width(), bitmap.height()), (616, 670));
}

// Keep the banner's decoded-pixel budget but allow tall developer artwork.
// The previous 1200px vertical cap shrunk text in 610x2134 store panels.
fn hero_size(w: u32, h: u32) -> (u32, u32) {
    fit_hero(w, h, 2880., 1200.)
}

fn fit_hero(w: u32, h: u32, max_width: f64, max_height: f64) -> (u32, u32) {
    let (w, h) = (w as f64, h as f64);
    let scale = (max_width * max_height / (w * h))
        .sqrt()
        .min(max_width / w)
        .min(4096. / h)
        .min(1.);
    ((w * scale).max(1.) as u32, (h * scale).max(1.) as u32)
}

// Some legacy Steam URLs return a featureless opaque plate with HTTP 200.
// Do not reject a real single-colour wordmark with a transparent background.
fn has_art_detail(image: &image::DynamicImage) -> bool {
    use image::GenericImageView;
    let (w, h) = image.dimensions();
    if w < 2 || h < 2 {
        return false;
    }
    let base = image.get_pixel(w / 2, h / 2);
    let mut ink = false;
    let mut clear = false;
    for y in (0..h).step_by((h / 64).max(1) as usize) {
        for x in (0..w).step_by((w / 96).max(1) as usize) {
            let p = image.get_pixel(x, y);
            if p[3] < 32 {
                clear = true;
            } else {
                ink = true;
                if p[3].abs_diff(base[3]) > 32 || (0..3).any(|i| p[i].abs_diff(base[i]) > 8) {
                    return true;
                }
            }
            if ink && clear {
                return true;
            }
        }
    }
    false
}

#[test]
fn steam_placeholder_is_not_a_logo() {
    let grey = image::Rgba([75, 75, 75, 255]);
    let mut plate = image::RgbaImage::from_pixel(640, 360, grey);
    plate.put_pixel(0, 0, image::Rgba([75, 75, 75, 245]));
    assert!(!has_art_detail(&plate.into()));
    let mut mark = image::RgbaImage::new(100, 50);
    assert!(!has_art_detail(&mark.clone().into()));
    for x in 20..80 {
        mark.put_pixel(x, 23, grey);
    }
    assert!(has_art_detail(&mark.into()));
}

#[test]
#[ignore = "public Steam versioned logo"]
fn live_versioned_steam_logo_fallback() {
    let key = register("steam-2807960".into(), Default::default());
    let image = external_art(key, Kind::Logo, &Default::default()).unwrap();
    assert!(has_art_detail(&image));
    assert!(image.width() > 80);
}

fn decode((name, kind): Key) -> <Art as Asset>::Output {
    use Kind::*;
    if let AppIcon(id) = kind {
        return app_icons::Icon::source(name, id).decode();
    }
    #[cfg(any(test, feature = "previews"))]
    let (name, kind) = match name {
        "cyberpunk-shot0" => ("cyberpunk", News(0)),
        "cyberpunk-shot1" => ("cyberpunk", News(1)),
        "cyberpunk-shot2" => ("cyberpunk", News(2)),
        _ => (name, kind),
    };
    let file = match kind {
        Cover => "cover.jpg",
        Logo | MistLogo => "logo.png",
        News(_) => "",
        _ if name == "aw2" => "hero.webp",
        _ => "hero.jpg",
    };
    let path = if let News(n) = kind {
        ["jpg", "png", "jpeg"]
            .into_iter()
            .map(|ext| format!("{name}/news{n}.{ext}"))
            .find(|p| Files::get(p).is_some())
            .unwrap_or_else(|| format!("{name}/hero.jpg"))
    } else {
        format!("{name}/{file}")
    };
    let custom = custom::is_custom(name);
    let mut image = if custom {
        custom::image(name).ok_or_else(|| ImageCacheError::Asset(name.into()))?
    } else if let Some(files) = local_files(name) {
        external_art(name, kind, &files)
            .ok_or_else(|| ImageCacheError::Asset(path.clone().into()))?
    } else {
        let bytes = Files::get(&path).ok_or_else(|| ImageCacheError::Asset(path.into()))?;
        decode_asset(bytes.data.as_ref()).map_err(|e| ImageCacheError::Image(Arc::new(e)))?
    };
    let (w, h) = (image.width(), image.height());
    match kind {
        Cover => image = image.thumbnail(360, 540),
        AppIcon(_) => unreachable!(),
        Face => {
            let (x, y, scale) = match name {
                "hollow-knight" => (0.66, 0.39, 0.78),
                "apex" => (0.54, 0.28, 0.48),
                "cs2" => (0.72, 0.36, 0.53),
                "deadlock" => (0.19, 0.47, 0.58),
                "rdr2" => (0.74, 0.3, 0.5),
                "cyberpunk" => (0.64, 0.34, 0.62),
                _ => (0.56, 0.39, 0.62),
            };
            let s = (h as f32 * scale) as u32;
            image = image
                .crop_imm(
                    (w as f32 * x - s as f32 / 2.) as u32,
                    (h as f32 * y - s as f32 / 2.) as u32,
                    s,
                    s,
                )
                .thumbnail(80, 80);
        }
        Logo | MistLogo => {
            // Library logos have different amounts of transparent padding.
            let bitmap = image.into_rgba8();
            let (mut l, mut r, mut t, mut b) = (w, 0, h, 0);
            let (mut dark, mut count) = (0u64, 0u64);
            for (x, y, p) in bitmap.enumerate_pixels() {
                if p[3] < 24 {
                    continue;
                }
                if kind != MistLogo && p[3] >= 160 {
                    count += 1;
                    dark += u64::from(
                        p[0] as u32 * 54 + p[1] as u32 * 183 + p[2] as u32 * 19 < 105 * 256,
                    );
                }
                l = l.min(x);
                r = r.max(x);
                t = t.min(y);
                b = b.max(y);
            }
            if l < r && t < b {
                let mut logo =
                    image::imageops::crop_imm(&bitmap, l, t, r + 1 - l, b + 1 - t).to_image();
                if !custom && prepare_logo(&mut logo) {
                    dark = 0;
                }
                image = image::DynamicImage::ImageRgba8(logo);
            } else {
                image = image::DynamicImage::ImageRgba8(bitmap);
            }
            if kind != MistLogo {
                let ratio = image.width() as f32 / image.height().max(1) as f32;
                LOGOS
                    .write()
                    .unwrap()
                    .insert(name, (ratio, dark * 5 > count * 3));
            }
        }
        Small | News(_) => image = image.thumbnail(720, 360),
        Feature => {
            if w > 1280 || h > 800 {
                image = image.thumbnail(1280, 800)
            }
        }
        Ambient => image = reflection(&image),
        Soft => image = image.thumbnail(315, 120).blur(3.2),
        Hero => {
            let (tw, th) = if custom {
                fit_hero(w, h, 4096., 2160.)
            } else {
                hero_size(w, h)
            };
            if (tw, th) != (w, h) {
                image = image.resize_exact(tw, th, image::imageops::FilterType::Triangle);
            }
        }
    }
    if kind == Hero {
        let thumb = image.thumbnail(14, 7).into_rgb8();
        let mut channels = [0u32; 3];
        let mut total = 0;
        for pixel in thumb.pixels() {
            let weight = 1 + (pixel.0.iter().max().unwrap() - pixel.0.iter().min().unwrap()) as u32;
            for k in 0..3 {
                channels[k] += pixel[k] as u32 * weight;
            }
            total += weight;
        }
        let [r, g, b] = channels.map(|v| v / total.max(1));
        TONES
            .write()
            .unwrap()
            .insert(name, (r << 16) | (g << 8) | b);
    }
    if kind == MistLogo {
        image = image.thumbnail(190, 85).blur(3.5);
    }
    Ok(render_bitmap(image))
}
// User-supplied guide covers are not game assets. Avoid leaking one static
// art registry key per guide. Decode only visible covers and cap both input and output.
struct CommunityCover<const EDGE: u32>;
fn guide_path(url: &str) -> Option<&str> {
    let path = url.strip_prefix("https://images.steamusercontent.com")?;
    let (id, hash) = path
        .strip_prefix("/ugc/")?
        .strip_suffix('/')?
        .split_once('/')?;
    (!id.is_empty()
        && id.len() <= 20
        && id.bytes().all(|c| c.is_ascii_digit())
        && hash.len() == 40
        && hash.bytes().all(|c| c.is_ascii_hexdigit()))
    .then_some(path)
}
impl<const EDGE: u32> Asset for CommunityCover<EDGE> {
    type Source = String;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;
    fn load(
        key: String,
        _cx: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        #[cfg(all(test, feature = "previews"))]
        let fixture = community_tests::loading_fixture(_cx);
        async move {
            let path =
                guide_path(&key).ok_or_else(|| ImageCacheError::Asset("community-cover".into()))?;
            #[cfg(all(test, feature = "previews"))]
            if fixture {
                return Ok(community_tests::image());
            }
            let dir = crate::library::data_path().join("art").join("ugc");
            community_image::<EDGE>(&dir, path, || {
                static_bytes("images.steamusercontent.com", path)
            })
        }
    }
}

const STATIC_LIMIT: usize = 2 * 1024 * 1024;

// Keep the existing key and slot layout for immutable public community covers.
fn community_image<const EDGE: u32>(
    dir: &std::path::Path,
    path: &str,
    fetch: impl FnOnce() -> Result<Vec<u8>, ImageCacheError>,
) -> Result<Arc<RenderImage>, ImageCacheError> {
    disk::Slots::Covers.get(dir, path, fetch, |data| decode_static::<EDGE>(data, true))
}

fn static_bytes(host: &str, path: &str) -> Result<Vec<u8>, ImageCacheError> {
    crate::native::fetch_progress(host, path, false, Some(STATIC_LIMIT + 1), |_| {})
        .filter(|b| b.len() <= STATIC_LIMIT)
        .ok_or_else(|| ImageCacheError::Asset("steam-art".into()))
}

fn static_image<const EDGE: u32>(
    host: &str,
    path: &str,
) -> Result<Arc<RenderImage>, ImageCacheError> {
    decode_static::<EDGE>(&static_bytes(host, path)?, false)
}

fn decode_static<const EDGE: u32>(
    bytes: &[u8],
    community_cover: bool,
) -> Result<Arc<RenderImage>, ImageCacheError> {
    use image::ImageFormat::{Gif, Jpeg, Png, WebP};
    let fail = || ImageCacheError::Asset("steam-art".into());
    if bytes.len() > STATIC_LIMIT {
        return Err(fail());
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| fail())?;
    match reader.format() {
        Some(Jpeg | Png | WebP) => {}
        // ImageReader::decode reads just the first frame, even for an animated GIF.
        Some(Gif) if community_cover => {}
        _ => return Err(fail()),
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2400);
    limits.max_image_height = Some(2400);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| fail())?;
    if community_cover && !has_art_detail(&image) {
        return Err(fail());
    }
    Ok(render_bitmap(image.thumbnail(EDGE, EDGE)))
}

struct EpicBadge;
impl Asset for EpicBadge {
    type Source = String;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;
    fn load(
        key: String,
        _: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        async move {
            let (host, path) = crate::achievements::epic::badge_source(&key)
                .ok_or_else(|| ImageCacheError::Asset("epic-badge".into()))?;
            static_image::<112>(host, path)
        }
    }
}
pub(crate) fn epic_badge(url: &str, side: f32) -> Option<Img> {
    crate::achievements::epic::badge_source(url)?;
    let key = url.to_owned();
    Some(framed(
        img(move |w: &mut Window, cx: &mut App| w.use_asset::<EpicBadge>(&key, cx)),
        side,
        side,
        9.,
    ))
}
#[cfg(test)]
#[test]
#[ignore = "Live public Epic achievement icon"]
fn live_epic_badge() {
    let (host,path)=crate::achievements::epic::badge_source("https://shared-static-prod.epicgames.com/epic-achievements/0741a5496ea5492e8bba61e9087b32f7/77f2b98e2cef40c8a7437518bf420e47/icons/6e4aee07aa1f3ed8d8b05e760262b43f").unwrap();
    assert!(static_image::<112>(host, path).is_ok());
}

struct ItemIcon;
fn load_item_icon(key: &str) -> Result<Arc<RenderImage>, ImageCacheError> {
    if key.is_empty()
        || key.len() > 1024
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(ImageCacheError::Asset("economy-key".into()));
    }
    static_image::<384>(
        "community.fastly.steamstatic.com",
        &format!("/economy/image/{key}/384fx288f"),
    )
}
impl Asset for ItemIcon {
    type Source = String;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;
    fn load(
        key: String,
        _: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        async move { load_item_icon(&key) }
    }
}
#[derive(Default)]
struct ItemIcons(std::collections::VecDeque<String>);
impl gpui::Global for ItemIcons {}
fn evict_item(key: &String, w: &mut Window, cx: &mut App) {
    if let Some(Ok(image)) = w.get_asset::<ItemIcon>(key, cx) {
        cx.drop_image(image, Some(w));
    }
    cx.remove_asset::<ItemIcon>(key);
}
pub(crate) fn clear_item_images(w: &mut Window, cx: &mut App) {
    if cx
        .try_global::<ItemIcons>()
        .is_some_and(|r| !r.0.is_empty())
    {
        for key in std::mem::take(&mut cx.global_mut::<ItemIcons>().0) {
            evict_item(&key, w, cx);
        }
    }
}
pub(crate) fn item_icon(key: String, w: f32, h: f32) -> Img {
    let image = img(move |win: &mut Window, cx: &mut App| {
        let lru = &mut cx.default_global::<ItemIcons>().0;
        lru.retain(|icon| icon != &key);
        lru.push_front(key.clone());
        if lru.len() > 2 * crate::inventory::PER_VIEW {
            if let Some(old) = lru.pop_back() {
                evict_item(&old, win, cx);
            }
        }
        win.use_asset::<ItemIcon>(&key, cx)
    });
    framed(image, w, h, 7.).object_fit(ObjectFit::Contain)
}
#[cfg(test)]
#[test]
#[ignore = "Live public Steam item image"]
fn live_inventory_icon() {
    let key = std::env::var("DASH_TEST_ITEM_ICON").expect("public Steam economy image key");
    assert!(load_item_icon(&key).is_ok());
}
#[test]
fn inventory_icons_reject_paths_and_urls() {
    for input in [
        "",
        "..",
        "https://steam.invalid/image",
        "a/b",
        "a?c",
        "a%3Fb",
    ] {
        assert!(load_item_icon(input).is_err());
    }
}
// The decoded asset is shared, but every window has its own sprite atlas.
// A weak handle lets us retire just that window's tile without starting a load.
struct CommunityEntry {
    key: String,
    image: std::sync::Weak<RenderImage>,
}

#[derive(Default)]
struct RecentCommunityImages<const EDGE: u32>(std::collections::VecDeque<CommunityEntry>);

impl<const EDGE: u32> RecentCommunityImages<EDGE> {
    fn touch(&mut self, key: &str, image: Option<&Arc<RenderImage>>) -> Option<CommunityEntry> {
        let mut entry = self
            .0
            .iter()
            .position(|entry| entry.key == key)
            .and_then(|pos| self.0.remove(pos))
            .unwrap_or_else(|| CommunityEntry {
                key: key.to_owned(),
                image: Default::default(),
            });
        if let Some(image) = image {
            entry.image = Arc::downgrade(image);
        }
        self.0.push_front(entry);
        let capacity = match EDGE {
            0..=200 => 64,
            // Workshop can show 24 covers plus an overscan row of up to 8.
            // Keep them across redraws (at most 54 MiB of decoded RGBA).
            660 => 32,
            201..=768 => 14,
            _ => 6,
        };
        if self.0.len() > capacity {
            self.0.pop_back()
        } else {
            None
        }
    }
}

#[test]
fn workshop_redraw_keeps_visible_covers_and_bounds_scrolled_history() {
    let mut keys = RecentCommunityImages::<660>::default();
    for count in [18, 24, 32] {
        for _ in 0..2 {
            for id in 0..count {
                assert!(keys.touch(&id.to_string(), None).is_none());
            }
        }
    }
    for id in 32..100 {
        let evicted = keys.touch(&id.to_string(), None).unwrap();
        assert_eq!(evicted.key, (id - 32).to_string());
    }
    assert_eq!(keys.0.len(), 32);
}

#[test]
fn community_cache_bounds_largest_images_and_keeps_recent_entries() {
    let mut keys = RecentCommunityImages::<1366>::default();
    for i in 0..6 {
        assert!(keys.touch(&i.to_string(), None).is_none());
    }
    assert!(keys.touch("0", None).is_none());
    assert!(keys.touch("0", None).is_none());
    assert_eq!(keys.touch("6", None).unwrap().key, "1");
    for i in 7..100 {
        keys.touch(&i.to_string(), None);
    }
    assert_eq!(keys.0.len(), 6);
}

#[derive(Default)]
struct CommunityWindows<const EDGE: u32>(
    std::collections::HashMap<gpui::WindowId, RecentCommunityImages<EDGE>>,
);
impl<const EDGE: u32> gpui::Global for CommunityWindows<EDGE> {}

fn evict_community<const EDGE: u32>(
    entry: CommunityEntry,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    if let Some(window) = window {
        if let Some(image) = entry.image.upgrade() {
            let _ = window.drop_image(image);
        }
    }
    if !cx
        .global::<CommunityWindows<EDGE>>()
        .0
        .values()
        .any(|recent| recent.0.iter().any(|other| other.key == entry.key))
    {
        cx.remove_asset::<CommunityCover<EDGE>>(&entry.key);
    }
}

fn release_community_size<const EDGE: u32>(
    id: gpui::WindowId,
    mut window: Option<&mut Window>,
    cx: &mut App,
) {
    if !cx
        .try_global::<CommunityWindows<EDGE>>()
        .is_some_and(|cache| cache.0.contains_key(&id))
    {
        return;
    }
    let cache = cx.global_mut::<CommunityWindows<EDGE>>();
    if let Some(recent) = cache.0.remove(&id) {
        for entry in recent.0 {
            evict_community::<EDGE>(entry, window.as_deref_mut(), cx);
        }
    }
}

pub(crate) fn release_community_window(w: &mut Window, cx: &mut App) {
    let id = w.window_handle().window_id();
    release_community_size::<176>(id, Some(w), cx);
    release_community_size::<660>(id, Some(w), cx);
    release_community_size::<768>(id, Some(w), cx);
    release_community_size::<1366>(id, Some(w), cx);
}

#[cfg(all(test, feature = "previews"))]
mod community_tests;

fn community_cover<const EDGE: u32>(url: &str, w: f32, h: f32, radius: f32) -> Option<Img> {
    guide_path(url)?;
    let key = url.to_owned();
    Some(framed(
        img(move |window: &mut Window, cx: &mut App| {
            if cx.try_global::<CommunityWindows<EDGE>>().is_none() {
                // One subscription per size for all windows, including lost
                // focus and native close paths that bypass panel callbacks.
                cx.on_window_closed(|cx, id| release_community_size::<EDGE>(id, None, cx))
                    .detach();
            }
            let result = window.use_asset::<CommunityCover<EDGE>>(&key, cx);
            if let Some(old) = cx
                .default_global::<CommunityWindows<EDGE>>()
                .0
                .entry(window.window_handle().window_id())
                .or_default()
                .touch(&key, result.as_ref().and_then(|image| image.as_ref().ok()))
            {
                evict_community::<EDGE>(old, Some(window), cx);
            }
            result
        }),
        w,
        h,
        radius,
    ))
}
pub fn guide_illustration(url: &str, width: f32, height: f32) -> gpui::Div {
    use gpui::{div, rgba};
    let frame = div()
        .w(px(width))
        .max_w_full()
        .h(px(height))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .overflow_hidden()
        .bg(rgba(0x0000003d))
        .text_size(px(14.))
        .text_color(rgba(0xffffffb0));
    let image = if width <= 500. {
        community_cover::<768>(url, width, height, 10.)
    } else {
        community_cover::<1366>(url, width, height, 10.)
    };
    let Some(image) = image else {
        return frame.child("Иллюстрация недоступна");
    };
    let status = |s: &'static str| {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(s)
            .into_any_element()
    };
    frame.child(
        image
            .max_w_full()
            .object_fit(ObjectFit::Contain)
            .with_loading(move || status("Загружаем иллюстрацию…"))
            .with_fallback(move || status("Иллюстрация недоступна")),
    )
}

pub fn guide_cover(url: &str, side: f32) -> Option<Img> {
    community_cover::<176>(url, side, side, 10.)
}
pub fn workshop_cover(url: &str, w: f32, h: f32, radius: f32) -> Option<Img> {
    community_cover::<660>(url, w, h, radius)
}
#[test]
fn guide_covers_are_bound_to_static_ugc_paths() {
    let valid = format!(
        "https://images.steamusercontent.com/ugc/234/{}/",
        "f".repeat(40)
    );
    assert!(guide_path(&valid).is_some());
    for bad in [
        valid.replace("/ugc/", "/x/../ugc/"),
        valid.replace(".com", ".com.evil.test"),
        valid.replace("234", "foo"),
        format!("{valid}?other"),
        valid.replace("ff", "zz"),
    ] {
        assert!(guide_path(&bad).is_none());
    }
}

#[test]
fn community_gif_cover_is_a_bounded_still() {
    let mut bytes = vec![];
    let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
    for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
        let mut frame = image::RgbaImage::from_pixel(2, 2, image::Rgba(color));
        frame.put_pixel(1, 1, image::Rgba([255; 4]));
        encoder.encode_frame(image::Frame::new(frame)).unwrap();
    }
    drop(encoder);
    assert!(decode_static::<2>(&bytes, false).is_err());
    assert!(decode_static::<2>(&bytes[..13], true).is_err());
    let mut oversized = bytes.clone();
    oversized[6..8].copy_from_slice(&2401u16.to_le_bytes());
    assert!(decode_static::<2>(&oversized, true).is_err());

    let dir = tempfile::tempdir().unwrap();
    let path = "/ugc/10323446235736981845/2B88FEB7A06C294431A731C40D3EA636539BE544/";
    let still = community_image::<2>(dir.path(), path, || Ok(bytes)).unwrap();
    assert_eq!(still.frame_count(), 1);
    assert_eq!(&still.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]); // BGRA
    let cached = community_image::<2>(dir.path(), path, || panic!("cache miss")).unwrap();
    assert_eq!(still.as_bytes(0), cached.as_bytes(0));
}

#[test]
fn community_cover_cache_reuses_valid_images_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = "/ugc/2/0123456789ABCDEF0123456789ABCDEF01234567/";
    let get = |data| community_image::<16>(dir.path(), path, || Ok(data));
    assert!(get(vec![0; STATIC_LIMIT + 1]).is_err());
    assert!(get(vec![1, 2, 3]).is_err());
    let png = |image: &image::RgbImage| {
        let mut buf = std::io::Cursor::new(Vec::new());
        image.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        buf.into_inner()
    };
    let mut image = image::RgbImage::from_pixel(2, 2, image::Rgb([75; 3]));
    assert!(get(png(&image)).is_err());
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    image.put_pixel(0, 0, image::Rgb([255; 3]));
    let bytes = png(&image);
    assert!(get(bytes.clone()).is_ok());
    assert!(community_image::<32>(dir.path(), path, || panic!("cache miss")).is_ok());
    let entry = dir
        .path()
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut wrong = path.as_bytes().to_vec();
    wrong[5] = b'3';
    wrong.extend_from_slice(&bytes);
    std::fs::write(&entry, wrong).unwrap();
    assert!(get(Vec::new()).is_err());
    assert!(get(bytes).is_ok());
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

pub(crate) fn render_bitmap(image: image::DynamicImage) -> Arc<RenderImage> {
    let mut data = image.into_rgba8();
    for pixel in data.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([image::Frame::new(data)]))
}

// Two scanlines at once. A new run starts only after transparent space.
// White tint keeps the alpha silhouette but destroys all shading within it.
#[derive(Clone, Copy, Default)]
struct InkRun {
    min: u8,
    max: u8,
    last: u8,
    white: u8,
    chroma: [i16; 2],
}

impl InkRun {
    #[inline]
    fn loses_detail(&mut self, ink: u8, alpha: u8, chroma: [i16; 2]) -> bool {
        // Composite over the charcoal toolbar, before and after white tint.
        let over = |value: u8| {
            ((value as u32 * alpha as u32 + 24 * (255 - alpha as u32) + 127) / 255) as u8
        };
        let (original, white) = (over(ink), over(255));
        if self.white == 0 {
            self.min = ink;
            self.max = ink;
        } else {
            // A single interior stroke matters even on a very small subtitle.
            // Compare signed contrast so a reversal also counts as lost detail.
            let before = original as i16 - self.last as i16;
            let after = white as i16 - self.white as i16;
            // Distinct inks can have the same luminance. White tint removes
            // that colour boundary even where the luminance test is silent.
            if (chroma[0] - self.chroma[0])
                .abs()
                .max((chroma[1] - self.chroma[1]).abs())
                >= 18
            {
                return true;
            }
            // A change in alpha alone can reverse the edge on black lettering.
            // That edge survives: only the ink changes, the mask remains intact.
            let varied_ink = ink.abs_diff(self.min).max(ink.abs_diff(self.max)) >= 12;
            if varied_ink
                && before.abs() >= 16
                && (before.signum() * after).max(0) * 2 < before.abs()
            {
                return true;
            }
            // Catch blurred edges that build up over several pixels.
            self.min = self.min.min(ink);
            self.max = self.max.max(ink);
            if self.max - self.min >= 24 {
                return true;
            }
        }
        self.chroma = chroma;
        self.last = original;
        self.white = white;
        false
    }
}

// Runs on the asset worker on the original pixels, before texture upload.
// Cost is linear in pixels, with just eight bytes of scratch space per column.
fn plain_dark_letters(image: &image::RgbaImage) -> bool {
    let (w, h) = image.dimensions();
    if w < 3 || h < 3 {
        return false;
    }
    let mut columns = vec![InkRun::default(); w as usize];
    let mut solid = 0u64;
    let mut dark = 0u64;
    let mut ink = [0u64; 16];
    let mut long_rows = 0u64;
    for row in image.rows() {
        let mut horizontal = InkRun::default();
        let mut run = 0;
        let mut longest = 0;
        for (p, vertical) in row.zip(&mut columns) {
            let [r, g, b, a] = p.0;
            if a < 64 {
                horizontal = InkRun::default();
                *vertical = InkRun::default();
                run = 0;
                continue;
            }
            let value = ((r as u32 * 54 + g as u32 * 183 + b as u32 * 19) / 256) as u8;
            let chroma = [r as i16 - g as i16, b as i16 - g as i16];
            if horizontal.loses_detail(value, a, chroma) || vertical.loses_detail(value, a, chroma)
            {
                return false;
            }
            if a < 160 {
                continue;
            }
            if r.max(g).max(b) - r.min(g).min(b) > 36 {
                return false;
            }
            run += 1;
            longest = longest.max(run);
            solid += 1;
            if value < 128 {
                dark += 1;
                ink[(value / 16) as usize] += 1;
            }
        }
        if longest * 100 >= w * 48 {
            long_rows += 1;
        }
    }
    let area = w as u64 * h as u64;
    solid >= 24
        && dark * 100 >= solid * 35
        && solid * 100 <= area * 78
        && long_rows * 100 < h as u64 * 7
        && ink.windows(2).map(|p| p[0] + p[1]).max().unwrap_or(0) * 100 >= dark * 94
}

// Both layouts share the original logo. Never relight individual pixels of
// illustrated marks: dark outlines and inner shadows are part of the drawing.
fn prepare_logo(logo: &mut image::RgbaImage) -> bool {
    if plain_dark_letters(logo) {
        for p in logo.pixels_mut().filter(|p| p[3] != 0) {
            p.0[..3].fill(255);
        }
        true
    } else {
        false
    }
}

type Measurements<T> =
    std::sync::LazyLock<std::sync::RwLock<std::collections::HashMap<&'static str, T>>>;
static LOGOS: Measurements<(f32, bool)> = std::sync::LazyLock::new(Default::default);
static TONES: Measurements<u32> = std::sync::LazyLock::new(Default::default);
pub fn logo_ratio(name: &str) -> Option<f32> {
    LOGOS.read().unwrap().get(name).map(|p| p.0)
}
pub fn dark_logo(name: &str) -> bool {
    LOGOS.read().unwrap().get(name).is_some_and(|p| p.1)
}
pub fn tone(name: &str, fallback: u32) -> u32 {
    TONES.read().unwrap().get(name).copied().unwrap_or(fallback)
}

// Ease the foreground all the way to the page colour before its geometry ends.
// The same 4×256 mask is shared by every game and every animation frame.
pub fn banner_mask(width: f32, height: f32) -> Img {
    static MASK: std::sync::LazyLock<Arc<RenderImage>> = std::sync::LazyLock::new(|| {
        let data = image::RgbaImage::from_fn(4, 256, |_, y| {
            let t = ((y as f32 - 127.) / 122.).clamp(0., 1.);
            let opacity = t * t * (3. - 2. * t);
            image::Rgba([24, 24, 24, (255. * opacity).round() as u8])
        });
        Arc::new(RenderImage::new([image::Frame::new(data)]))
    });
    img(Arc::clone(&MASK))
        .w(px(width))
        .h(px(height))
        .object_fit(ObjectFit::Fill)
}

// The reflected banner is a separate, cached background. The actual play
// bar samples the live D3D11 surface during composition.
fn reflection(image: &image::DynamicImage) -> image::DynamicImage {
    let base = image
        .resize_exact(156, 65, image::imageops::FilterType::Triangle)
        .flipv()
        .blur(9.)
        .into_rgba8();
    let smooth = |t: f32| {
        let v = t.clamp(0., 1.);
        v * v * (3. - 2. * v)
    };
    // Extend the blurred edge into the banner; leave a transparent guard at both ends.
    let surface = image::RgbaImage::from_fn(156, 91, |x, y| {
        // A dark bottom border in the source must not form a second, mirrored line.
        // Pull the seam colour from the blurred interior, then ease into the reflection.
        let depth = y.saturating_sub(26);
        let mut p = base[(x, depth)];
        let bridge = smooth(y as f32 / 19.) * (1. - smooth(depth as f32 / 40.));
        for c in 0..3 {
            p[c] = (p[c] as f32 * (1. - bridge) + base[(x, 22)][c] as f32 * bridge).round() as u8;
        }
        let fade_in = smooth((y as f32 - 1.) / 22.);
        let fade_out = 1. - smooth((y as f32 - 24.) / 64.);
        // Keep a hint of the banner on the dark page, even for bright yellow artwork.
        p[3] = (30. * fade_in * fade_out).round() as u8;
        p
    });
    image::DynamicImage::ImageRgba8(surface)
}

// Override GPUI's intrinsic aspect ratio for layout only. ObjectFit still
// uses the source ratio when cropping or fitting the sprite at paint time.
pub fn framed(image: Img, w: f32, h: f32, radius: f32) -> Img {
    image
        .w(px(w))
        .h(px(h))
        .min_w_0()
        .min_h_0()
        .max_w(px(w))
        .max_h(px(h))
        .aspect_ratio(w.max(1.) / h.max(1.))
        .flex_none()
        .overflow_hidden()
        .rounded(px(radius))
        .object_fit(ObjectFit::Cover)
}

pub fn picture(name: &'static str, kind: Kind, w: f32, h: f32, radius: f32) -> Img {
    if let Kind::AppIcon(id) = kind {
        return app_icons::image(name, id, w, h, radius);
    }
    framed(
        img(move |window: &mut Window, cx: &mut App| window.use_asset::<Art>(&(name, kind), cx)),
        w,
        h,
        radius,
    )
    .object_fit(if matches!(kind, Kind::Logo | Kind::MistLogo) {
        ObjectFit::Contain
    } else if kind == Kind::Ambient {
        ObjectFit::Fill
    } else {
        ObjectFit::Cover
    })
}

pub fn evict(name: &'static str, window: &mut Window, cx: &mut App) {
    for kind in [
        Kind::Hero,
        Kind::Logo,
        Kind::Soft,
        Kind::Ambient,
        Kind::MistLogo,
    ] {
        let key = (name, kind);
        if !cx.default_global::<RequestedArt>().0.remove(&key) {
            continue;
        }
        // remove_asset also cancels pending background decodes.
        if matches!(kind, Kind::Hero | Kind::Logo) {
            if let Some(Ok(image)) = window.get_asset::<Art>(&key, cx) {
                cx.drop_image(image, Some(window));
            }
        }
        cx.remove_asset::<Art>(&key);
    }
}

#[cfg(test)]
mod tests {
    fn load_logo(name: &str) -> image::RgbaImage {
        let bytes = super::Files::get(&format!("{name}/logo.png")).unwrap();
        let image = image::load_from_memory(bytes.data.as_ref())
            .unwrap()
            .into_rgba8();
        let (mut l, mut t, mut r, mut b) = (image.width(), image.height(), 0, 0);
        for (x, y, _) in image.enumerate_pixels().filter(|(_, _, p)| p[3] >= 24) {
            l = l.min(x);
            t = t.min(y);
            r = r.max(x);
            b = b.max(y);
        }
        image::imageops::crop_imm(&image, l, t, r - l + 1, b - t + 1).to_image()
    }
    #[core::prelude::v1::test]
    fn separate_dark_letters_become_white_without_changing_alpha() {
        let original = load_logo("cs2");
        let mut mark = original.clone();
        super::prepare_logo(&mut mark);
        assert!(original != mark);
        assert!(original
            .pixels()
            .zip(mark.pixels())
            .all(|(a, b)| a[3] == b[3] && (a[3] == 0 || b.0[..3] == [255, 255, 255])));
    }
    #[test]
    fn shaded_transparent_badge_preserves_dark_outlines() {
        let mut mark = image::RgbaImage::from_fn(160, 140, |x, y| {
            let r = (x as i32 - 80).pow(2) + (y as i32 - 70).pow(2);
            let ink = if r > 3300 {
                [0, 0, 0, 0]
            } else if r > 3000 {
                [167, 112, 64, 255]
            } else {
                [(x + 10) as u8, (y / 2) as u8, 18, 240]
            };
            image::Rgba(ink)
        });
        let original = mark.clone();
        assert!(!super::prepare_logo(&mut mark));
        assert_eq!(mark, original);
    }

    #[test]
    fn tall_editorial_art_keeps_the_original_text_within_the_same_texture_budget() {
        assert_eq!(super::hero_size(610, 2134), (610, 2134));
        assert_eq!(super::hero_size(1920, 1080), (1920, 1080));
        for (w, h) in [
            (4096, 2160),
            (800, 10000),
            (10000, 300),
            (2000, 3200),
            (2880, 1200),
        ] {
            let (x, y) = super::hero_size(w, h);
            assert!(x <= 2880 && y <= 4096 && x * y <= 2880 * 1200);
            assert!((x as i64 * h as i64 - y as i64 * w as i64).unsigned_abs() <= w.max(h) as u64);
        }
    }

    #[test]
    fn plates_and_colored_marks_keep_their_ink() {
        for name in ["witcher", "cyberpunk"] {
            let mut mark = load_logo(name);
            let before = mark.clone();
            super::prepare_logo(&mut mark);
            assert!(mark == before, "{name}");
        }
        let plate = image::RgbaImage::from_fn(160, 70, |x, y| {
            if y >= 52 && x > 10 && x < 150 {
                if x % 12 < 5 && (55..63).contains(&y) {
                    image::Rgba([255; 4])
                } else {
                    image::Rgba([8, 8, 8, 255])
                }
            } else {
                image::Rgba([0; 4])
            }
        });
        assert!(!super::plain_dark_letters(&plate));
    }
    #[test]
    fn a_tiny_caption_cannot_be_outvoted_by_the_main_wordmark() {
        use image::{Rgba, RgbaImage};
        let dark = Rgba([26, 26, 26, 255]);
        let base = RgbaImage::from_fn(540, 120, |x, y| {
            if x % 30 < 12 && y < 95 {
                dark
            } else {
                Rgba([0; 4])
            }
        });
        assert!(super::plain_dark_letters(&base));
        let mut subtle = base.clone();
        subtle.put_pixel(5, 12, Rgba([43, 21, 26, 255]));
        assert!(!super::plain_dark_letters(&subtle));
        // Narrow, off-centre caption, including semi-transparent and soft prints.
        for (paper, letter, alpha) in [
            (26, 247, 255),
            (232, 16, 255),
            (18, 160, 169),
            (30, 70, 255),
            (30, 49, 255),
            (22, 255, 90),
        ] {
            let mut plate = base.clone();
            for y in 104..116 {
                for x in 387..423 {
                    let v = if x % 6 == 0 && (107..113).contains(&y) {
                        letter
                    } else {
                        paper
                    };
                    plate.put_pixel(x, y, Rgba([v, v, v, alpha]));
                }
            }
            assert!(!super::plain_dark_letters(&plate));
        }
    }

    #[test]
    fn pure_black_ink_with_translucent_edges_keeps_its_shape() {
        let mut mark = image::RgbaImage::from_fn(160, 70, |x, _| {
            let alpha = match x % 20 {
                0 | 9 => 64,
                1..=8 => 255,
                _ => 0,
            };
            image::Rgba([0, 0, 0, alpha])
        });
        super::prepare_logo(&mut mark);
        assert_eq!(mark.get_pixel(0, 0).0, [255, 255, 255, 64]);
        assert_eq!(mark.get_pixel(1, 0).0, [255; 4]);
        assert_eq!(mark.get_pixel(14, 0).0, [0; 4]);
    }

    #[test]
    fn slow_vertical_transition_inside_an_opaque_island_is_not_flat_ink() {
        let mark = image::RgbaImage::from_fn(130, 92, |x, y| {
            if x < 12 {
                let v = 22 + (y / 2) as u8;
                image::Rgba([v, v, v, 255])
            } else if x % 27 < 13 {
                image::Rgba([23, 23, 23, 255])
            } else {
                image::Rgba([0; 4])
            }
        });
        assert!(!super::plain_dark_letters(&mark));
    }

    #[test]
    fn bundled_logo_decisions_and_scan_time() {
        // Time only the in-memory pass. Do not include PNG decoding or GPU upload.
        let mut total = std::time::Duration::ZERO;
        let mut changed = Vec::new();
        let mut count = 0;
        for path in super::Files::iter() {
            let Some(name) = path.strip_suffix("/logo.png") else {
                continue;
            };
            let mark = load_logo(name);
            let start = std::time::Instant::now();
            let decision = super::plain_dark_letters(&mark);
            total += start.elapsed();
            count += 1;
            if decision {
                changed.push(name.to_string());
            }
        }
        eprintln!("{count} logos in {total:?}, white: {changed:?}");
        for name in ["cs2", "dying-light"] {
            assert!(changed.iter().any(|s| s == name), "missed {name}");
        }
        assert!(!changed
            .iter()
            .any(|name| matches!(name.as_str(), "witcher" | "cyberpunk" | "arc" | "gta")));
    }
    #[test]
    fn reflection_is_inverted_and_fades_without_a_bottom_seam() {
        let test = image::RgbaImage::from_fn(160, 80, |_, y| {
            if y < 40 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        let image = super::reflection(&image::DynamicImage::ImageRgba8(test)).into_rgba8();
        assert!(image.get_pixel(4, 0)[2] > 200);
        let last = image.height() - 1;
        assert!(image.get_pixel(4, last)[0] > 200);
        let alpha = |y| image.get_pixel(0, y)[3];
        assert_eq!(
            (alpha(0), alpha(1), alpha(last - 1), alpha(last)),
            (0, 0, 0, 0)
        );
        let peak = (0..=last).max_by_key(|&y| alpha(y)).unwrap();
        assert!((28..=31).contains(&alpha(peak)) && peak > 5 && peak < last - 5);
        for y in 1..=last {
            assert!(alpha(y).abs_diff(alpha(y - 1)) <= 4);
            assert!(if y <= peak {
                alpha(y) >= alpha(y - 1)
            } else {
                alpha(y) <= alpha(y - 1)
            });
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "public Steam library art for a wishlist row without catalog assets"]
fn live_wish_library_image() {
    let key = register("steam-1091500".to_owned(), Default::default());
    assert!(decode((key, Kind::Small)).is_ok());
}

#[cfg(test)]
#[test]
#[ignore = "Live regional Steam API and artwork"]
fn live_release_art() {
    let rows = crate::library::network::major_releases("ua");
    assert!(!rows.is_empty());
    let mut ids = vec![4435490, 2272360, 4530370];
    for row in rows.iter().take(10) {
        println!("{} {} {}", row.date, row.offer.id, row.offer.name);
        assert!(
            crate::library::network::release_window(crate::library::now()).contains(&row.released)
        );
        if !ids.contains(&row.offer.id) {
            ids.push(row.offer.id)
        }
    }
    let mut missing = Vec::new();
    for id in ids {
        let key = register(format!("steam-{id}"), Default::default());
        let hero = decode((key, Kind::Hero)).is_ok();
        let logo = decode((key, Kind::Logo)).is_ok();
        println!("{id} banner={hero} logo={logo}");
        if !hero || !logo {
            missing.push(id);
        }
    }
    assert!(missing.is_empty(), "{missing:?}");
}

#[cfg(test)]
#[test]
#[ignore = "Anonymous public product and catalog timing on isolated cache"]
fn storefront_first_content() {
    use crate::library::{network, Region};
    use std::{collections::HashMap, thread, time::Instant};
    let region = Region::test_market("ua");
    for pass in 1..=2 {
        let clock = Instant::now();
        let (send, recv) = tokio::sync::oneshot::channel();
        thread::scope(|scope| {
            let worker =
                scope.spawn(|| crate::product_data::fetch_page(1426210, region, Some(send)));
            let preview = recv.blocking_recv().unwrap();
            assert!(!preview.media.is_empty());
            let first = clock.elapsed();
            let full = worker.join().unwrap().unwrap();
            println!(
                "Pass {pass}, Steam preview {:?}, gallery and core {:?}, {} media",
                first,
                clock.elapsed(),
                full.media.len()
            );
        });
        let clock = Instant::now();
        let final_page = std::cell::RefCell::new(None);
        network::store_stream(region, &[], &HashMap::new(), Default::default(), |page| {
            println!(
                "Store {:?} Steam {}, Epic {}, giveaways {} + {}, complete {}",
                clock.elapsed(),
                page.listings().count(),
                page.epic_sales.len(),
                page.gifts.len(),
                page.epic.len(),
                page.complete
            );
            if page.complete {
                *final_page.borrow_mut() = Some(page);
            }
        });
        let page = final_page.into_inner().unwrap();
        assert!(page.listings().count() > 50 && !page.epic_sales.is_empty());
        let keys: Vec<_> = page
            .epic_sales
            .iter()
            .take(6)
            .map(|p| p.offer.cover)
            .chain(page.listings().filter_map(|o| o.poster).take(6))
            .collect();
        let clock = Instant::now();
        let ready = thread::scope(|scope| {
            let jobs: Vec<_> = keys
                .iter()
                .map(|&name| scope.spawn(move || decode((name, Kind::Hero)).is_ok()))
                .collect();
            jobs.into_iter()
                .map(|job| usize::from(job.join().unwrap()))
                .sum::<usize>()
        });
        println!(
            "{} of {} store images ready after {:?}",
            ready,
            keys.len(),
            clock.elapsed()
        );
        assert_eq!(ready, keys.len());
    }
}
