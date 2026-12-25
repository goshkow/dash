use gpui::{
    img, prelude::*, px, App, Asset, AssetSource, ImageCacheError, Img, ObjectFit, RenderImage,
    SharedString, StyledImage, Window,
};
use rust_embed::RustEmbed;
use std::{borrow::Cow, sync::Arc};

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
type Remote = [String; 3];
static LINKS: std::sync::LazyLock<
    std::sync::RwLock<std::collections::HashMap<&'static str, Remote>>,
> = std::sync::LazyLock::new(Default::default);
pub fn remote(key: String, urls: Remote) -> &'static str {
    let id = register(key, Default::default());
    LINKS.write().unwrap().insert(id, urls);
    id
}
static MEDIA: std::sync::LazyLock<
    std::sync::RwLock<std::collections::HashMap<&'static str, LocalFiles>>,
> = std::sync::LazyLock::new(Default::default);
pub fn register(key: String, pics: LocalFiles) -> &'static str {
    let mut store = MEDIA.write().unwrap();
    if let Some((id, _)) = store.get_key_value(key.as_str()) {
        return id;
    }
    let id: &'static str = key.leak();
    store.insert(id, pics);
    id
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
impl Asset for Art {
    type Source = Key;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;
    // GPUI calls the loader on its background executor once per key.
    fn load(
        key: Key,
        _: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        async move { decode(key) }
    }
}
fn decode((name, kind): Key) -> <Art as Asset>::Output {
    use Kind::*;
    if let AppIcon(id) = kind {
        // Steam caches the small square as a hash.jpg beside the library artwork folders.
        static CACHE: std::sync::LazyLock<std::path::PathBuf> = std::sync::LazyLock::new(|| {
            crate::native::steam_folder().join("appcache/librarycache")
        });
        if id != 0 {
            if let Ok(files) = std::fs::read_dir(CACHE.join(id.to_string())) {
                for file in files.flatten() {
                    let path = file.path();
                    if path.extension().and_then(|v| v.to_str()) != Some("jpg") {
                        continue;
                    }
                    if let Ok(icon) = image::open(path) {
                        if icon.width() == icon.height() && icon.width() >= 16 {
                            return Ok(render_bitmap(icon.thumbnail(48, 48)));
                        }
                    }
                }
            }
        }
        return decode((name, Face));
    }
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
    let local = MEDIA.read().unwrap().get(name).cloned();
    let raw = if let Some(files) = local {
        let slot = match kind {
            Cover => 0,
            Logo | MistLogo => 2,
            _ => 1,
        };
        let file = files[slot].clone().filter(|p|p.is_file()).or_else(|| {
            use crate::library::network::{image_cache,steam_art};
            let remote = LINKS.read().unwrap().get(name).map(|p|p[slot].clone());
            if let Some(file)=remote.and_then(|url|image_cache(&url)){return Some(file);}
            let id = name.strip_prefix("steam-").or_else(||name.strip_prefix("release-")).or_else(||name.strip_prefix("pick-"))?.parse::<u32>().ok()?;
            if let Some(urls)=crate::library::network::cached_steam_art(id) {
                if let Some(path)=image_cache(&urls[slot]) {
                    LINKS.write().unwrap().entry(name).or_insert(urls);
                    return Some(path);
                }
            }
            let resource = ["library_600x900.jpg","library_hero.jpg","logo.png"][slot];
            let base = format!("https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{id}/{resource}");
            image_cache(&base).or_else(|| {
                let urls = steam_art(id)?;
                let file = urls[slot].clone();
                LINKS.write().unwrap().insert(name, urls);
                image_cache(&file)
            }).or_else(|| if slot==2 {crate::library::network::hashed_logo(id)}else{None})
        }).or_else(|| if slot == 1 {files[0].clone()} else {None})
            .ok_or_else(||ImageCacheError::Asset(path.clone().into()))?;
        Cow::Owned(std::fs::read(file).map_err(|_| ImageCacheError::Asset(path.clone().into()))?)
    } else {
        Files::get(&path)
            .ok_or_else(|| ImageCacheError::Asset(path.into()))?
            .data
    };
    let mut image =
        image::load_from_memory(raw.as_ref()).map_err(|e| ImageCacheError::Image(Arc::new(e)))?;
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
                if kind == Logo && p[3] >= 160 {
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
                if prepare_logo(&mut logo) {
                    dark = 0;
                }
                image = image::DynamicImage::ImageRgba8(logo);
            } else {
                image = image::DynamicImage::ImageRgba8(bitmap);
            }
            if kind == Logo {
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
            if w > 2880 || h > 1200 {
                image = image.thumbnail(2880, 1200)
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
fn render_bitmap(image: image::DynamicImage) -> Arc<RenderImage> {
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
