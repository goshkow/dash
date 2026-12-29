//! Both file picker and SteamGridDB imports become metadata-free stills.
//! Preferences only refer to the final PNG by its content hash.
use super::Slot;
use crate::install;
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader};
#[cfg(test)]
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, ErrorKind, Read},
    os::windows::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, FILE_FLAG_OPEN_REPARSE_POINT};

type Import<T> = Result<T, &'static str>;
const LOCAL: &str = "Выберите локальный файл без ссылок и перенаправлений.";
const INVALID: &str = "Не удалось прочитать изображение. Выберите PNG, JPG, WebP, GIF или ICO.";
const SIZE: &str = "Выберите изображение до 32 МБ, 32 Мп и 8192 пикселей по стороне.";
const STORE: &str =
    "Не удалось сохранить изображение. Проверьте место на диске и доступ к папке DASH.";
const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;

// Exercise the real import and lookup paths with a scoped, thread-local
// cache. A test worker without an explicit root must never publish a file.
#[cfg(test)]
thread_local! {
    static TEST_ROOT: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn with_test_root<R>(root: &Path, run: impl FnOnce() -> R) -> R {
    struct Restore(Option<PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_ROOT.set(self.0.take());
        }
    }
    let _reset = Restore(TEST_ROOT.replace(Some(root.to_owned())));
    run()
}

fn path_at(root: &Path, hash: &str) -> Option<PathBuf> {
    if hash.len() != 64
        || !hash.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
        || !root.is_absolute()
        || !matches!(root.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
    {
        return None;
    }
    Some(root.join("artwork").join(format!("{hash}.png")))
}

pub(crate) fn path(hash: &str) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(root) = TEST_ROOT.with_borrow(Clone::clone) {
        return path_at(&root, hash);
    }
    path_at(&crate::library::data_path(), hash)
}

fn open(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn read_local(path: &Path) -> Import<Vec<u8>> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(LOCAL);
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return Err(LOCAL);
    };
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    let parent = path.parent().ok_or(LOCAL)?;
    let name = path.file_name().and_then(|f| f.to_str()).ok_or(LOCAL)?;
    if !path.is_absolute()
        || install::relative(name).is_err()
        || !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3)
        || (parent.parent().is_some() && !install::is_local_folder(parent))
    {
        return Err(LOCAL);
    }
    let file = open(path).map_err(|_| INVALID)?;
    install::file_info(&file).map_err(|_| LOCAL)?;
    let size = file.metadata().map_err(|_| INVALID)?.len();
    if size > MAX_FILE {
        return Err(SIZE);
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(size + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if size == 0 || bytes.len() as u64 != size {
        return Err(INVALID);
    }
    Ok(bytes)
}

fn decode_error(error: image::ImageError) -> &'static str {
    if matches!(error, image::ImageError::Limits(_)) {
        SIZE
    } else {
        INVALID
    }
}

fn decode(bytes: &[u8]) -> Import<DynamicImage> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(SIZE);
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| INVALID)?;
    if !matches!(
        reader.format(),
        Some(
            ImageFormat::Png
                | ImageFormat::Jpeg
                | ImageFormat::WebP
                | ImageFormat::Gif
                | ImageFormat::Ico
        )
    ) {
        return Err(INVALID);
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 {
        return Err(INVALID);
    }
    if w > MAX_SIDE
        || h > MAX_SIDE
        || u64::from(w) * u64::from(h) > 32_000_000
        || decoder.total_bytes() > 128 * 1024 * 1024
    {
        return Err(SIZE);
    }
    let orientation = decoder.orientation().map_err(decode_error)?;
    // ImageDecoder reads the first frame without collecting an animation.
    let mut image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    image.apply_orientation(orientation);
    Ok(image)
}

fn normalize(bytes: &[u8], slot: Slot) -> Import<Vec<u8>> {
    let (max_w, max_h) = match slot {
        Slot::Cover => (1200, 1800),
        Slot::Hero => (3840, 2160),
        Slot::Logo => (2048, 1024),
        Slot::Icon => (512, 512),
    };
    let mut pixels = decode(bytes)?.into_rgba8();
    if pixels.width() > max_w || pixels.height() > max_h {
        // Filter premultiplied colors so hidden RGB from transparent pixels
        // cannot leave a fringe on the edge of a logo or icon.
        for pixel in pixels.pixels_mut() {
            let a = u16::from(pixel[3]);
            if a != 255 {
                for c in &mut pixel.0[..3] {
                    *c = ((u16::from(*c) * a + 127) / 255) as u8;
                }
            }
        }
        pixels = DynamicImage::ImageRgba8(pixels)
            .resize(max_w, max_h, image::imageops::FilterType::Triangle)
            .into_rgba8();
        for pixel in pixels.pixels_mut() {
            let a = u16::from(pixel[3]);
            if a > 0 && a < 255 {
                for c in &mut pixel.0[..3] {
                    *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    }
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &pixels,
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(decode_error)?;
    Ok(png)
}

fn cached(destination: &Path, png: &[u8]) -> Import<bool> {
    if !destination.parent().is_some_and(install::is_local_folder) {
        return Ok(false);
    }
    let mut file = match open(destination) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(STORE),
    };
    if install::file_info(&file).map_err(|_| STORE)?.nNumberOfLinks != 1 {
        return Err(STORE);
    }
    if file.metadata().map_err(|_| STORE)?.len() != png.len() as u64 {
        return Ok(false);
    }
    let mut buffer = [0; 16 * 1024];
    for expected in png.chunks(buffer.len()) {
        let chunk = &mut buffer[..expected.len()];
        file.read_exact(chunk).map_err(|_| STORE)?;
        if chunk != expected {
            return Ok(false);
        }
    }
    Ok(true)
}

fn import_at(root: &Path, bytes: &[u8], slot: Slot) -> Import<String> {
    let png = normalize(bytes, slot)?;
    let hash = super::digest(&png);
    let destination = path_at(root, &hash).ok_or(STORE)?;
    if !cached(&destination, &png)? {
        // DASH validates the directory chain and destination for reparse
        // points, then syncs and atomically renames a sibling temporary file.
        install::write_metadata(&destination, &png).map_err(|_| STORE)?;
    }
    Ok(hash)
}

pub(super) fn import(path: &Path, slot: Slot) -> Import<String> {
    import_bytes(&read_local(path)?, slot)
}

pub(super) fn import_bytes(bytes: &[u8], slot: Slot) -> Import<String> {
    #[cfg(test)]
    let root = TEST_ROOT.with_borrow(Clone::clone).ok_or(STORE)?;
    #[cfg(not(test))]
    let root = crate::library::data_path();
    import_at(&root, bytes, slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn encoded(image: RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        let mut img = DynamicImage::ImageRgba8(image);
        if format == ImageFormat::Jpeg {
            img = DynamicImage::ImageRgb8(img.into_rgb8());
        }
        img.write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        encoded(
            RgbaImage::from_pixel(w, h, Rgba([10, 30, 70, 255])),
            ImageFormat::Png,
        )
    }

    fn normalized(bytes: &[u8], slot: Slot) -> RgbaImage {
        let data = normalize(bytes, slot).unwrap();
        image::load_from_memory_with_format(&data, ImageFormat::Png)
            .unwrap()
            .into_rgba8()
    }

    #[test]
    fn each_slot_fits_its_box_and_small_transparent_art_is_unchanged() {
        for (slot, (w, h), expected) in [
            (Slot::Cover, (2400, 6), (1200, 3)),
            (Slot::Hero, (7680, 6), (3840, 3)),
            (Slot::Logo, (4, 2048), (2, 1024)),
            (Slot::Icon, (1024, 8), (512, 4)),
        ] {
            assert_eq!(normalized(&png(w, h), slot).dimensions(), expected);
        }
        let pixels = RgbaImage::from_fn(32, 12, |x, _| Rgba([25, 99, 185, (x * 8) as u8]));
        let data = encoded(pixels.clone(), ImageFormat::Png);
        assert_eq!(normalized(&data, Slot::Logo), pixels);
    }

    #[test]
    fn shrinking_a_logo_preserves_alpha_without_hidden_color_fringes() {
        let pixels = RgbaImage::from_fn(4096, 4, |x, _| {
            if x % 2 == 0 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 255, 0, 0])
            }
        });
        let reduced = normalized(&encoded(pixels, ImageFormat::Png), Slot::Logo);
        assert_eq!(reduced.dimensions(), (2048, 2));
        let pixel = reduced.get_pixel(1024, 0);
        assert_eq!(&pixel.0[..3], &[255, 0, 0]);
        assert!(pixel[3] > 0 && pixel[3] < 255);
    }

    #[test]
    fn jpeg_webp_and_ico_are_decoded_by_content_and_gif_uses_only_frame_one() {
        for format in [ImageFormat::Jpeg, ImageFormat::WebP, ImageFormat::Ico] {
            let data = encoded(RgbaImage::from_pixel(16, 16, Rgba([9, 8, 7, 255])), format);
            assert_eq!(normalized(&data, Slot::Icon).dimensions(), (16, 16));
        }
        let mut bytes = Vec::new();
        {
            let mut gif = image::codecs::gif::GifEncoder::new(&mut bytes);
            for rgba in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                let image = RgbaImage::from_pixel(4, 2, Rgba(rgba));
                gif.encode_frame(image::Frame::new(image)).unwrap();
            }
        }
        let first = normalized(&bytes, Slot::Cover);
        assert!(first.pixels().all(|p| p.0 == [255, 0, 0, 255]));
    }

    #[test]
    fn local_input_rejects_bad_paths_oversize_and_invalid_bytes_before_publication() {
        let tmp = tempfile::tempdir().unwrap();
        for name in [
            r"\\server\share\a.png",
            r"\\?\C:\a.png",
            r"C:\a.png:stream",
            "a.png",
        ] {
            assert_eq!(read_local(Path::new(name)), Err(LOCAL));
        }
        let big = tmp.path().join("large.png");
        fs::File::create(&big)
            .unwrap()
            .set_len(MAX_FILE + 1)
            .unwrap();
        assert_eq!(read_local(&big), Err(SIZE));
        assert_eq!(
            import_at(tmp.path(), &png(MAX_SIDE + 1, 1), Slot::Icon),
            Err(SIZE)
        );
        assert!(import_at(tmp.path(), b"broken image", Slot::Cover).is_err());
        assert!(!tmp.path().join("artwork").exists());
    }

    #[test]
    fn local_and_downloaded_art_share_an_atomic_verified_cache() {
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("DashLauncher");
        let original = tmp.path().join("original.data");
        let bytes = png(12, 9);
        fs::write(&original, &bytes).unwrap();
        let hash = import_at(&root, &read_local(&original).unwrap(), Slot::Hero).unwrap();
        assert_eq!(fs::read(&original).unwrap(), bytes);
        let dest = path_at(&root, &hash).unwrap();
        assert_eq!(dest, root.join("artwork").join(format!("{hash}.png")));
        let saved = fs::read(&dest).unwrap();
        let digest: [u8; 32] = Sha256::digest(&saved).into();
        assert_eq!(
            hash,
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        for invalid in [
            hash.to_uppercase(),
            hash[..63].to_owned(),
            format!("../{}", &hash[3..]),
        ] {
            assert!(path_at(&root, &invalid).is_none());
        }
        // A reimport must succeed even while the viewer denies replacement.
        let viewer = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&dest)
            .unwrap();
        assert_eq!(import_at(&root, &bytes, Slot::Hero).unwrap(), hash);
        drop(viewer);
        fs::write(&dest, vec![0; saved.len()]).unwrap();
        assert_eq!(import_at(&root, &bytes, Slot::Hero).unwrap(), hash);
        assert_eq!(fs::read(&dest).unwrap(), saved);
        assert_eq!(fs::read_dir(dest.parent().unwrap()).unwrap().count(), 1);
        let shared = tmp.path().join("shared.png");
        fs::hard_link(&dest, &shared).unwrap();
        assert_eq!(import_at(&root, &bytes, Slot::Hero), Err(STORE));
        assert_eq!(fs::read(shared).unwrap(), saved);
    }
}
