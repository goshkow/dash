//! SteamGridDB previews live only in GPUI's asset cache for the open page.
use crate::art;
use gpui::{img, App, Asset, ImageCacheError, Img, ObjectFit, RenderImage, StyledImage, Window};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::{io::Cursor, sync::Arc};

const EDGE: u32 = 512;
const MAX_SIDE: u32 = 4096;
const MAX_PIXELS: u64 = 4096 * 2160;

struct Thumbnail;

fn unavailable() -> ImageCacheError {
    ImageCacheError::Asset("steamgriddb-preview".into())
}

impl Asset for Thumbnail {
    type Source = String;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        url: String,
        _: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        // GPUI polls the asset future on its background executor. The CDN
        // downloader validates the URL and sends no API credentials.
        async move {
            if cfg!(any(test, feature = "previews")) {
                return Err(unavailable());
            }
            let bytes = super::grid::download(&url).map_err(|_| unavailable())?;
            decode(&bytes)
                .map(art::render_bitmap)
                .ok_or_else(unavailable)
        }
    }
}

fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    if bytes.len() > 16 * 1024 * 1024 {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
    ) {
        return None;
    }
    // Missing thumb URLs can fall back to the full banner. Check its
    // dimensions and decoded byte count before allocating the first frame.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(48 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if !(1..=MAX_SIDE).contains(&w)
        || !(1..=MAX_SIDE).contains(&h)
        || u64::from(w) * u64::from(h) > MAX_PIXELS
        || decoder.total_bytes() > MAX_PIXELS * 4
    {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    let mut bitmap = DynamicImage::from_decoder(decoder).ok()?;
    bitmap.apply_orientation(orientation);
    if w.max(h) <= EDGE {
        return Some(bitmap);
    }
    if !bitmap.color().has_alpha() {
        return Some(bitmap.thumbnail(EDGE, EDGE));
    }

    // Downsample premultiplied pixels to avoid bleeding transparent RGB
    // into the outlines of logos. GPUI expects straight alpha afterwards.
    let mut pixels = bitmap.into_rgba8();
    for pixel in pixels.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for value in &mut pixel.0[..3] {
            *value = ((u16::from(*value) * alpha + 127) / 255) as u8;
        }
    }
    let mut thumb = DynamicImage::ImageRgba8(pixels)
        .thumbnail(EDGE, EDGE)
        .into_rgba8();
    for pixel in thumb.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for value in &mut pixel.0[..3] {
                *value = ((u16::from(*value) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Some(DynamicImage::ImageRgba8(thumb))
}

pub(crate) fn picture(url: &str, w: f32, h: f32) -> Img {
    let key = url.to_owned();
    let image =
        img(move |window: &mut Window, cx: &mut App| window.use_asset::<Thumbnail>(&key, cx));
    art::framed(image, w, h, 0.).object_fit(ObjectFit::Contain)
}

pub(super) fn evict(url: &str, cx: &mut App) {
    // remove_asset also cancels a pending load. Querying the asset first
    // would start a request for thumbnails that were never visible.
    cx.remove_asset::<Thumbnail>(&url.to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn png(pixels: RgbaImage) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        pixels.write_to(&mut bytes, ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn thumbnail_preserves_transparency_and_discards_hidden_color() {
        let small = RgbaImage::from_pixel(19, 8, Rgba([22, 38, 77, 120]));
        assert_eq!(decode(&png(small.clone())).unwrap().into_rgba8(), small);
        let logo = RgbaImage::from_fn(1024, 4, |x, _| {
            if x % 2 == 0 {
                Rgba([255, 0, 0, 0])
            } else {
                Rgba([0, 255, 0, 255])
            }
        });
        let thumb = decode(&png(logo)).unwrap().into_rgba8();
        assert_eq!(thumb.dimensions(), (512, 2));
        assert!(thumb
            .pixels()
            .all(|p| matches!(p.0, [0, 255, 0, 127..=128])));
    }

    #[test]
    fn rejects_damaged_and_oversized_previews() {
        assert!(decode(b"not an image").is_none());
        let bytes = png(RgbaImage::new(8, 8));
        assert!(decode(&bytes[..bytes.len() / 2]).is_none());
        assert!(decode(&png(RgbaImage::new(1, MAX_SIDE + 1))).is_none());
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn offline_thumbnails_are_evicted_per_url(cx: &mut gpui::TestAppContext) {
        let a = "https://cdn2.steamgriddb.com/thumb/a.png".to_owned();
        let b = "https://cdn2.steamgriddb.com/thumb/b.png".to_owned();
        cx.update(|cx| {
            let _ = cx.fetch_asset::<Thumbnail>(&a);
            let _ = cx.fetch_asset::<Thumbnail>(&b);
        });
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(matches!(cx.fetch_asset::<Thumbnail>(&a), Some(Err(_))));
            evict(&a, cx);
            assert!(!cx.has_asset::<Thumbnail>(&a));
            assert!(cx.has_asset::<Thumbnail>(&b));
            evict(&b, cx);
        });
    }
}
