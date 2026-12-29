//! A library slot refers to the content of a validated local PNG. Neither the
//! catalog key nor the Steam/Epic icon table is changed by a library override.
use super::{app_icons::Icon, register, LOGOS, MEDIA, TONES};
use gpui::App;
use std::path::PathBuf;

const PREFIX: &str = "dash-art-";

pub(super) fn is_custom(name: &str) -> bool {
    name.starts_with(PREFIX)
}

pub(crate) fn register_custom(hash: &str, path: PathBuf) -> &'static str {
    // One digest can be the source of several slots. Register all three file
    // positions so has_logo and local_banner also work for the shared key.
    register(
        format!("{PREFIX}{hash}"),
        [Some(path.clone()), Some(path.clone()), Some(path)],
    )
}

pub(super) fn image(name: &str) -> Option<image::DynamicImage> {
    let path = MEDIA.read().unwrap().get(name)?[0].clone()?;
    let mut reader = image::ImageReader::open(path).ok()?;
    reader.set_format(image::ImageFormat::Png);
    // A managed file can still be replaced after import.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

pub(crate) fn evict_custom(name: &'static str, cx: &mut App) {
    if !is_custom(name) {
        return;
    }
    super::remove_matching_art(cx, |key, _| key.0 == name);
    cx.remove_asset::<Icon>(&Icon::Library(name));
    LOGOS.write().unwrap().remove(name);
    TONES.write().unwrap().remove(name);
    // Keep the content registration for any other slot using this digest.
    // GPUI drops inactive atlas tiles once the asset's RenderImage is gone.
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{dark_logo, decode, fit_hero, has_logo, local_banner, logo_ratio, Kind};
    #[cfg(feature = "previews")]
    use crate::art::Art;

    fn sample(alpha: u8) -> (tempfile::TempDir, &'static str) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.png");
        let logo = image::RgbaImage::from_fn(32, 32, |x, _| {
            if (4..28).contains(&x) {
                image::Rgba([0; 4])
            } else {
                image::Rgba([16, 18, 20, alpha])
            }
        });
        logo.save(&path).unwrap();
        let digest = crate::artwork::digest(&std::fs::read(&path).unwrap());
        let key = register_custom(&digest, path.clone());
        assert_eq!(key, format!("dash-art-{digest}"));
        assert!(std::ptr::eq(key, register_custom(&digest, path)));
        (dir, key)
    }

    #[test]
    fn custom_png_keeps_its_ink_and_overrides_only_the_requested_icon() {
        let (_dir, key) = sample(255);
        assert!(has_logo(key) && local_banner(key));
        for kind in [Kind::Logo, Kind::AppIcon(0), Kind::AppIcon(730)] {
            let image = decode((key, kind)).unwrap();
            assert_eq!(&image.as_bytes(0).unwrap()[..4], &[20, 18, 16, 255]);
        }
        assert_eq!(logo_ratio(key), Some(1.));
        assert!(dark_logo(key));
        assert!(Icon::source(key, 730) == Icon::source(key, 0));
        assert!(matches!(
            Icon::source("steam-730", 730),
            Icon::Steam(730, _)
        ));
        for kind in [
            Kind::Cover,
            Kind::Hero,
            Kind::Soft,
            Kind::Ambient,
            Kind::Small,
            Kind::Feature,
            Kind::MistLogo,
        ] {
            assert!(decode((key, kind)).is_ok());
        }
        assert_eq!(fit_hero(3840, 2160, 4096., 2160.), (3840, 2160));
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn evict_all_requested_variants_without_touching_a_shared_store_key(
        cx: &mut gpui::TestAppContext,
    ) {
        let (_dir, key) = sample(240);
        let variants = [
            Kind::Cover,
            Kind::Hero,
            Kind::Small,
            Kind::AppIcon(0),
            Kind::AppIcon(730),
        ];
        cx.update(|cx| {
            for kind in variants {
                let _ = cx.fetch_asset::<Art>(&(key, kind));
            }
            let _ = cx.fetch_asset::<Art>(&("cs2", Kind::Cover));
            evict_custom("cs2", cx);
            assert!(cx.has_asset::<Art>(&(key, Kind::AppIcon(730))));
            evict_custom(key, cx);
            for kind in variants {
                assert!(!cx.has_asset::<Art>(&(key, kind)));
            }
            assert!(cx.has_asset::<Art>(&("cs2", Kind::Cover)));
        });
        assert!(decode((key, Kind::Hero)).is_ok());
    }
}
