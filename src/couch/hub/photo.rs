//! A wallpaper is an owned, metadata-free still. Only its content key is
//! persisted in preferences. Never keep a link back to the user's original.
use super::*;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf, Prefix},
    sync::Arc,
};
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, FILE_FLAG_OPEN_REPARSE_POINT};

type PhotoResult<T> = Result<T, &'static str>;
const LOCAL: &str = "Выберите файл на локальном диске.";
const INVALID: &str = "Не удалось прочитать изображение. Выберите JPG, PNG или WebP.";
const SIZE: &str = "Выберите изображение до 32 МБ, 36 Мп и 8192 пикселей по стороне.";
const STORE: &str = "Не удалось сохранить фон. Проверьте свободное место и доступ к папке DASH.";
const MAX_FILE: u64 = 32 * 1024 * 1024;

fn photo_path(root: &Path, owner: u64, key: &str) -> Option<PathBuf> {
    if owner == 0 || key.len() != 64 || !key.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    Some(
        root.join("hub")
            .join(owner.to_string())
            .join(format!("{key}.jpg")),
    )
}

pub(crate) fn hub_photo_path(owner: u64, key: &str) -> Option<PathBuf> {
    let root = crate::library::data_path();
    if !root.is_absolute()
        || !matches!(root.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
    {
        return None;
    }
    photo_path(&root, owner, key)
}

pub(crate) fn hub_photo_forget(owner: u64, key: &str) {
    let Some(path) = hub_photo_path(owner, key) else {
        return;
    };
    if path.parent().is_some_and(crate::install::is_local_folder)
        && fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
    {
        let _ = fs::remove_file(path);
    }
}

fn read_local(path: &Path) -> PhotoResult<Vec<u8>> {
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
        || crate::install::relative(name).is_err()
        || !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3)
        || (parent.parent().is_some() && !crate::install::is_local_folder(parent))
    {
        return Err(LOCAL);
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| INVALID)?;
    crate::install::file_info(&file).map_err(|_| LOCAL)?;
    let metadata = file.metadata().map_err(|_| INVALID)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(INVALID);
    }
    if metadata.len() > MAX_FILE {
        return Err(SIZE);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(SIZE);
    }
    Ok(bytes)
}

fn encode(bytes: &[u8]) -> PhotoResult<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| INVALID)?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP)
    ) {
        return Err(INVALID);
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| {
        if matches!(e, image::ImageError::Limits(_)) {
            SIZE
        } else {
            INVALID
        }
    })?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > 36_000_000 || decoder.total_bytes() > 144_000_000 {
        return Err(SIZE);
    }
    let orientation = decoder.orientation().map_err(|_| INVALID)?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
    img.apply_orientation(orientation);
    // Composite before shrinking so invisible color channels cannot bleed
    // into the JPEG around the edges of a transparent PNG.
    let pixels = if img.color().has_alpha() {
        let rgba = img.into_rgba8();
        image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            let [r, g, b, a] = rgba.get_pixel(x, y).0;
            let a = u32::from(a);
            image::Rgb([r, g, b].map(|c| ((u32::from(c) * a + 20 * (255 - a) + 127) / 255) as u8))
        })
    } else {
        img.into_rgb8()
    };
    let (w, h) = pixels.dimensions();
    let units = (w / 16).min(h / 9);
    if units == 0 {
        return Err("Для фона нужно изображение не меньше 16 × 9 пикселей.");
    }
    let (cw, ch) = (16 * units, 9 * units);
    let center = image::imageops::crop_imm(&pixels, (w - cw) / 2, (h - ch) / 2, cw, ch);
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92);
    if units > 240 {
        let small =
            image::imageops::resize(&*center, 3840, 2160, image::imageops::FilterType::Lanczos3);
        encoder.encode_image(&small)
    } else {
        encoder.encode_image(&*center)
    }
    .map_err(|_| INVALID)?;
    Ok(out)
}

enum Draft {
    Cached(String),
    Write(String, PathBuf, tempfile::NamedTempFile),
}

impl Draft {
    fn prepare(owner: u64, path: &Path) -> PhotoResult<Self> {
        let jpeg = encode(&read_local(path)?)?;
        let key = Sha256::digest(&jpeg)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let destination = hub_photo_path(owner, &key).ok_or(STORE)?;
        Self::stage(key, destination, &jpeg)
    }

    fn stage(key: String, destination: PathBuf, jpeg: &[u8]) -> PhotoResult<Self> {
        let dir = destination.parent().ok_or(STORE)?;
        // Check each component before entering the next; create_dir_all
        // alone could follow an existing junction to a remote location.
        let base = dir.ancestors().nth(3).ok_or(STORE)?;
        if !crate::install::is_local_folder(base) {
            return Err(STORE);
        }
        for folder in dir
            .ancestors()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            if let Err(e) = fs::create_dir(folder) {
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(STORE);
                }
            }
            if !crate::install::is_local_folder(folder) {
                return Err(STORE);
            }
        }
        // A re-selected screenshot may already be displayed by GPUI. Reuse
        // it only after checking its bytes; don't replace an open image.
        if read_local(&destination).is_ok_and(|stored| stored == jpeg) {
            return Ok(Self::Cached(key));
        }
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| STORE)?;
        file.write_all(jpeg)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| STORE)?;
        Ok(Self::Write(key, destination, file))
    }

    fn publish(self) -> PhotoResult<String> {
        match self {
            Self::Cached(key) => Ok(key),
            Self::Write(key, destination, file) => {
                file.persist(destination).map_err(|_| STORE)?;
                Ok(key)
            }
        }
    }
}

impl Launcher {
    pub(crate) fn pick_hub_photo(&mut self, cx: &mut Cx) {
        let owner = self.rt.profile_key;
        if cfg!(any(test, feature = "previews"))
            || self.demo
            || owner == 0
            || owner != self.rt.selected_profile_key()
            || !self.rt.couch.active
            || !self.rt.couch.hub.editing()
            || self.rt.couch.hub.photo_ticket.is_some()
        {
            return;
        }
        let sessions = (self.rt.steam.generation, self.rt.egs.generation);
        let ticket = Arc::new(());
        self.rt.couch.hub.photo_ticket = Some(ticket.clone());
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Выбрать фон".into()),
        });
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let current = |app: &Launcher| {
                app.rt.couch.active
                    && app.rt.couch.hub.editing()
                    && owner == app.rt.profile_key
                    && owner == app.rt.selected_profile_key()
                    && sessions == (app.rt.steam.generation, app.rt.egs.generation)
                    && app
                        .rt
                        .couch
                        .hub
                        .photo_ticket
                        .as_ref()
                        .is_some_and(|t| Arc::ptr_eq(t, &ticket))
            };
            let result = match picker.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                    if weak.update(cx, |a, _| current(a)).unwrap_or(false) {
                        let source = paths.remove(0);
                        cx.background_executor()
                            .spawn(async move { Draft::prepare(owner, &source) })
                            .await
                            .map(Some)
                    } else {
                        Ok(None)
                    }
                }
                Ok(Ok(None)) => Ok(None),
                Ok(Ok(Some(paths))) if paths.is_empty() => Ok(None),
                _ => Err("Не удалось открыть окно выбора фона."),
            };
            let _ = weak.update(cx, |app, cx| {
                let ready = current(app);
                let pending = &mut app.rt.couch.hub.photo_ticket;
                if !pending.as_ref().is_some_and(|t| Arc::ptr_eq(t, &ticket)) {
                    return;
                }
                *pending = None;
                if ready {
                    match result.and_then(|draft| draft.map(Draft::publish).transpose()) {
                        Ok(Some(key)) => app.accept_hub_photo(key, cx),
                        Ok(None) => {}
                        Err(error) => app.notice(error),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{encode, photo_path, read_local, Draft, INVALID, LOCAL, SIZE};
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use std::{fs, io::Cursor, path::Path};

    fn image_bytes(pixels: RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        let mut image = DynamicImage::ImageRgba8(pixels);
        if format == ImageFormat::Jpeg {
            image = DynamicImage::ImageRgb8(image.into_rgb8());
        }
        image.write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    #[::core::prelude::v1::test]
    fn centered_still_respects_alpha_and_accepts_all_wallpaper_formats() {
        let source = RgbaImage::from_fn(64, 18, |x, _| {
            if (16..48).contains(&x) {
                Rgba([40, 170, 90, 255])
            } else {
                Rgba([220, 0, 0, 255])
            }
        });
        for fmt in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP] {
            let jpeg = encode(&image_bytes(source.clone(), fmt)).unwrap();
            let rgb = image::load_from_memory_with_format(&jpeg, ImageFormat::Jpeg)
                .unwrap()
                .to_rgb8();
            assert_eq!(rgb.dimensions(), (32, 18));
            assert!(rgb.pixels().all(|p| p[1] > p[0]));
        }
        let transparent = RgbaImage::from_pixel(32, 60, Rgba([255, 0, 0, 0]));
        let jpeg = encode(&image_bytes(transparent, ImageFormat::Png)).unwrap();
        let rgb = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert_eq!(rgb.dimensions(), (32, 18));
        assert!(rgb.as_raw().iter().all(|v| v.abs_diff(20) <= 2));
    }

    #[::core::prelude::v1::test]
    fn reject_server_device_and_alternate_stream_before_opening_them() {
        for p in [
            r"\\server\share\picture.png",
            r"\\?\UNC\server\share\a.jpg",
            r"C:\photos\NUL.jpg",
            r"C:\photos\file.jpg:stream",
            r"C:photo.png",
            r"relative.png",
        ] {
            assert_eq!(read_local(Path::new(p)), Err(LOCAL));
        }
        assert_eq!(encode(b"GIF89a"), Err(INVALID));
        let wide = image_bytes(RgbaImage::new(8193, 10), ImageFormat::Png);
        assert_eq!(encode(&wide), Err(SIZE));
    }

    #[::core::prelude::v1::test]
    fn canceled_draft_has_no_active_file_and_identical_key_replaces_only_its_slot() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("DashLauncher");
        let key = "a".repeat(64);
        let path = photo_path(&root, 1, &key).unwrap();
        assert_ne!(photo_path(&root, 2, &key).unwrap(), path);
        assert!(photo_path(&root, 0, &key).is_none());
        assert!(photo_path(&root, 1, &format!("../{}", "a".repeat(61))).is_none());
        let prepare = || Draft::stage(key.clone(), path.clone(), b"private draft").unwrap();
        drop(prepare());
        assert!(!path.exists());
        assert_eq!(prepare().publish().unwrap(), key);
        assert!(matches!(prepare(), Draft::Cached(_)));
        assert_eq!(fs::read(path.as_path()).unwrap(), b"private draft");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}
