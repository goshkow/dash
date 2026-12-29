//! A local draft owns the decoded pixels. Only the JPEG shown in the preview
//! can be sent, even if the source file changes after the picker closes.
use super::{community_edit::Session, editor::Tab, Cx, Launcher, D};
use gpui::RenderImage;
use image::{imageops, DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbImage};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
    sync::Arc,
};

const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_DECODED: u64 = 96 * 1024 * 1024;
const EDGE: u32 = 512;
const IO_ERROR: &str = "Не удалось открыть файл изображения.";
const INVALID: &str = "Не удалось прочитать изображение.";
const TOO_LARGE: &str = "Выберите изображение до 16 МБ.";
const PIXELS: &str = "Выберите фото до 24 Мп и 8192 пикселей по стороне.";
const PREPARE: &str = "Не удалось подготовить аватар.";

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Crop {
    // Fraction of the available travel on each axis, including both endpoints.
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            x: 0.5,
            y: 0.5,
            zoom: 1.,
        }
    }
}

impl Crop {
    fn square(self, (w, h): (u32, u32)) -> (u32, u32, u32) {
        let side = (w.min(h) as f32 / self.zoom.clamp(1., 4.)).round().max(1.) as u32;
        let start = |len, pan: f32| ((len - side) as f32 * pan.clamp(0., 1.)).round() as u32;
        (start(w, self.x), start(h, self.y), side)
    }

    fn pan(&mut self, size: (u32, u32), dx: f32, dy: f32, display: f32) {
        let (_, _, side) = self.square(size);
        let offset = |len, delta: f32, p: f32| {
            if len == side {
                0.5
            } else {
                (p - delta * side as f32 / display / (len - side) as f32).clamp(0., 1.)
            }
        };
        self.x = offset(size.0, dx, self.x);
        self.y = offset(size.1, dy, self.y);
    }
}

#[derive(Clone)]
pub(crate) struct AvatarFile(Arc<RgbImage>);

pub(crate) struct Avatar {
    pub jpeg: Vec<u8>,
    pub preview: Arc<RenderImage>,
}

impl AvatarFile {
    pub fn open(path: &Path) -> Result<Self, &'static str> {
        #[cfg(windows)]
        {
            use std::path::{Component, Prefix};
            use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
            let mut parts = path.components();
            let Some(Component::Prefix(prefix)) = parts.next() else {
                return Err(IO_ERROR);
            };
            let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
                return Err(IO_ERROR);
            };
            let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
            if !matches!(parts.next(), Some(Component::RootDir))
                || !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 5 | 6)
            {
                return Err("Выберите изображение на локальном диске.");
            }
        }
        let file = File::open(path).map_err(|_| IO_ERROR)?;
        let meta = file.metadata().map_err(|_| IO_ERROR)?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(INVALID);
        }
        if meta.len() > MAX_FILE {
            return Err(TOO_LARGE);
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(MAX_FILE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| IO_ERROR)?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(TOO_LARGE);
        }
        let mut reader = ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|_| INVALID)?;
        use ImageFormat::{Gif, Jpeg, Png, WebP};
        if !matches!(reader.format(), Some(Jpeg | Png | WebP | Gif)) {
            return Err("Выберите JPG, PNG, GIF или WebP.");
        }
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        let mut decoder = reader.into_decoder().map_err(|error| match error {
            image::ImageError::Limits(_) => PIXELS,
            _ => INVALID,
        })?;
        let (w, h) = decoder.dimensions();
        if w == 0
            || h == 0
            || u64::from(w) * u64::from(h) > 24_000_000
            || decoder.total_bytes() > MAX_DECODED
        {
            return Err(PIXELS);
        }
        let orientation = decoder.orientation().map_err(|_| INVALID)?;
        let mut image = DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
        image.apply_orientation(orientation);
        // Flatten before resampling. Fully transparent pixels can contain
        // arbitrary RGB data, which must not appear in the submitted photo.
        let rgb = if image.color().has_alpha() {
            let rgba = image.into_rgba8();
            RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
                let [r, g, b, a] = rgba.get_pixel(x, y).0;
                let a = u32::from(a);
                let blend =
                    |v: u8, bg: u32| ((u32::from(v) * a + bg * (255 - a) + 127) / 255) as u8;
                image::Rgb([blend(r, 27), blend(g, 40), blend(b, 56)])
            })
        } else {
            image.into_rgb8()
        };
        Ok(Self(Arc::new(rgb)))
    }

    pub fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    pub fn prepare(&self, crop: Crop) -> Result<Avatar, &'static str> {
        let (x, y, side) = crop.square(self.dimensions());
        let square = imageops::crop_imm(&*self.0, x, y, side, side);
        let pixels = imageops::resize(&*square, EDGE, EDGE, imageops::FilterType::Lanczos3);
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
            .encode_image(&pixels)
            .map_err(|_| PREPARE)?;
        if jpeg.len() > 1_000_000 {
            return Err(PREPARE);
        }
        let decoded =
            image::load_from_memory_with_format(&jpeg, ImageFormat::Jpeg).map_err(|_| PREPARE)?;
        Ok(Avatar {
            jpeg,
            preview: crate::art::render_bitmap(decoded),
        })
    }
}

struct Draft {
    session: Option<Session>,
    file: AvatarFile,
    crop: Crop,
    avatar: Avatar,
}

impl Draft {
    fn open(path: &Path, session: Option<Session>) -> Result<Self, &'static str> {
        let file = AvatarFile::open(path)?;
        let crop = Crop::default();
        let avatar = file.prepare(crop)?;
        Ok(Self {
            session,
            file,
            crop,
            avatar,
        })
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    #[default]
    Idle,
    Choosing,
    Cropping,
    Saving,
}

#[derive(Default)]
pub(crate) struct State {
    draft: Option<Draft>,
    saved: Option<Arc<RenderImage>>,
    pub serial: u64,
    pub phase: Phase,
    pub error: Option<&'static str>,
    pub dragging: Option<(f32, f32)>,
}

impl State {
    pub fn preview(&self) -> Option<Arc<RenderImage>> {
        self.draft
            .as_ref()
            .map(|d| d.avatar.preview.clone())
            .or_else(|| self.saved.clone())
    }

    pub fn dirty(&self) -> bool {
        self.draft.is_some()
    }

    pub fn saving(&self) -> bool {
        self.phase == Phase::Saving
    }

    pub fn crop(&self) -> Crop {
        self.draft.as_ref().map_or_else(Crop::default, |d| d.crop)
    }

    fn begin(&mut self, phase: Phase) -> u64 {
        self.phase = phase;
        self.error = None;
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }

    pub fn discard(&mut self, cx: &mut Cx) {
        if self.saving() {
            return;
        }
        self.begin(Phase::Idle);
        self.dragging = None;
        if let Some(draft) = self.draft.take() {
            // Mouse callbacks temporarily remove the window from App.windows.
            let image = draft.avatar.preview;
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Cx) {
        self.phase = Phase::Idle;
        self.discard(cx);
        if let Some(saved) = self.saved.take() {
            cx.defer(move |cx| cx.drop_image(saved, None));
        }
    }
}

impl Launcher {
    fn current_avatar_job(&self, revision: u64, serial: u64) -> bool {
        self.editor_open()
            && self.editor_revision() == revision
            && self.rt.decorations.editor.avatar.serial == serial
    }

    pub(crate) fn pick_avatar_file(&mut self, cx: &mut Cx) {
        if !self.editor_open() || self.rt.decorations.editor.avatar.phase != Phase::Idle {
            return;
        }
        let revision = self.editor_revision();
        let session = Session::capture(self);
        let serial = self.rt.decorations.editor.avatar.begin(Phase::Choosing);
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Выбрать аватар".into()),
        });
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = match picker.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                    let path = paths.remove(0);
                    cx.background_executor()
                        .spawn(async move { Draft::open(&path, session) })
                        .await
                        .map(Some)
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err(IO_ERROR),
            };
            let _ = weak.update(cx, |app, cx| {
                if !app.current_avatar_job(revision, serial) {
                    return;
                }
                let state = &mut app.rt.decorations.editor.avatar;
                state.phase = Phase::Idle;
                match result {
                    Ok(Some(draft)) => {
                        state.discard(cx);
                        state.draft = Some(draft);
                    }
                    Ok(None) => {}
                    Err(error) => state.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn pan_avatar_file(&mut self, x: f32, y: f32, display: f32, cx: &mut Cx) {
        let state = &mut self.rt.decorations.editor.avatar;
        let (Some((px, py)), Some(draft)) = (state.dragging, &state.draft) else {
            return;
        };
        state.dragging = Some((x, y));
        let mut crop = draft.crop;
        crop.pan(draft.file.dimensions(), x - px, y - py, display);
        self.crop_avatar_file(crop, cx);
    }

    pub(crate) fn crop_avatar_file(&mut self, crop: Crop, cx: &mut Cx) {
        if !self.editor_open() {
            return;
        }
        let state = &mut self.rt.decorations.editor.avatar;
        let Some(draft) = &mut state.draft else {
            return;
        };
        if draft.crop == crop || !matches!(state.phase, Phase::Idle | Phase::Cropping) {
            return;
        }
        draft.crop = crop;
        if state.phase == Phase::Idle {
            self.prepare_avatar_file(cx);
        }
        cx.notify();
    }

    // At most one encode runs at a time. Drag events replace the pending crop.
    // Saving stays disabled until the current crop and preview match.
    fn prepare_avatar_file(&mut self, cx: &mut Cx) {
        let revision = self.editor_revision();
        let state = &mut self.rt.decorations.editor.avatar;
        let Some(draft) = &state.draft else { return };
        let (file, crop) = (draft.file.clone(), draft.crop);
        let serial = state.begin(Phase::Cropping);
        let job = cx
            .background_executor()
            .spawn(async move { file.prepare(crop) });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |app, cx| {
                if !app.current_avatar_job(revision, serial) {
                    return;
                }
                let state = &mut app.rt.decorations.editor.avatar;
                let Some(draft) = &mut state.draft else {
                    return;
                };
                state.phase = Phase::Idle;
                match result {
                    Ok(avatar) => {
                        let old = std::mem::replace(&mut draft.avatar, avatar);
                        cx.drop_image(old.preview, None);
                        if draft.crop != crop {
                            app.prepare_avatar_file(cx);
                        }
                    }
                    Err(error) => {
                        state.discard(cx);
                        state.error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn save_avatar_file(&mut self, revision: u64, serial: u64, cx: &mut Cx) {
        if !self.current_avatar_job(revision, serial)
            || self.rt.decorations.editor.tab != Tab::Avatar
            || self.rt.decorations.editor.discard.is_some()
            || self.wardrobe_open()
            || self.popup != D::None
            || self.demo
            || cfg!(any(test, feature = "previews"))
        {
            return;
        }
        let session = self
            .rt
            .decorations
            .editor
            .avatar
            .draft
            .as_ref()
            .and_then(|d| d.session.clone())
            .filter(|s| s.matches(self));
        let state = &mut self.rt.decorations.editor.avatar;
        if state.phase != Phase::Idle || !state.dirty() {
            return;
        }
        let (Some(session), Some(service)) = (session, crate::accounts::service()) else {
            state.error = Some("Подключите Steam и выберите файл заново.");
            cx.notify();
            return;
        };
        let Some(draft) = &state.draft else { return };
        let jpeg = draft.avatar.jpeg.clone();
        let serial = state.begin(Phase::Saving);
        let api = session.clone();
        let job = service.spawn(async move { api.upload(&jpeg).await });
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result = job
                .await
                .map_err(|_| "Не удалось связаться со Steam.")
                .and_then(|r| r.map_err(|e| e.message()));
            let _ = weak.update(cx, |app, cx| {
                if !app.current_avatar_job(revision, serial) {
                    return;
                }
                let matches = session.matches(app);
                let state = &mut app.rt.decorations.editor.avatar;
                state.phase = Phase::Idle;
                match result {
                    _ if !matches => state.clear(cx),
                    Ok(hash) => {
                        if let Some(draft) = state.draft.take() {
                            if let Some(old) = state.saved.replace(draft.avatar.preview) {
                                cx.drop_image(old, None);
                            }
                        }
                        app.avatar_saved(hash, cx);
                    }
                    Err(error) => state.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use image::{Rgb, Rgba, RgbaImage};

    #[test]
    fn crop_stays_in_bounds_and_follows_dragging() {
        let mut crop = Crop::default();
        assert_eq!(crop.square((400, 200)), (100, 0, 200));
        crop.pan((400, 200), 92., 500., 184.);
        assert_eq!(crop.square((400, 200)), (0, 0, 200));
        crop.zoom = 2.;
        crop.pan((400, 200), -900., -400., 184.);
        assert_eq!(crop.square((400, 200)), (300, 100, 100));
        assert_eq!(crop.square((1, 200)), (0, 199, 1));
        assert_eq!(crop.square((5, 5)), (2, 2, 3));
    }

    #[test]
    fn signature_selects_decoder_and_only_the_preview_jpeg_survives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("фото.jpg");
        RgbImage::from_fn(64, 32, |x, _| {
            if x < 32 {
                Rgb([255, 0, 0])
            } else {
                Rgb([0, 0, 255])
            }
        })
        .save_with_format(&path, ImageFormat::Png)
        .unwrap();
        let file = AvatarFile::open(&path).unwrap();
        drop(dir);
        for x in [0., 1.] {
            let avatar = file
                .prepare(Crop {
                    x,
                    ..Default::default()
                })
                .unwrap();
            assert!(avatar.jpeg.len() <= 1_000_000);
            assert_eq!(
                image::guess_format(&avatar.jpeg).unwrap(),
                ImageFormat::Jpeg
            );
            let sent = image::load_from_memory(&avatar.jpeg).unwrap().into_rgb8();
            assert_eq!(sent.dimensions(), (EDGE, EDGE));
            let [r, g, b] = sent.get_pixel(0, 0).0;
            assert!(if x == 0. {
                r > 240 && b < 10
            } else {
                b > 240 && r < 10
            });
            let preview = avatar.preview.as_bytes(0).unwrap();
            assert_eq!(&preview[..4], &[b, g, r, 255]);
            assert_eq!(avatar.preview.frame_count(), 1);
        }
    }

    #[test]
    fn transparent_pixels_and_later_gif_frames_are_excluded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("avatar");
        let image = |color| RgbaImage::from_pixel(8, 8, Rgba(color));
        for format in [ImageFormat::Png, ImageFormat::WebP] {
            image([255, 0, 0, 0])
                .save_with_format(&path, format)
                .unwrap();
            let file = AvatarFile::open(&path).unwrap();
            assert_eq!(file.0.get_pixel(0, 0).0, [27, 40, 56]);
        }
        let mut gif = image::codecs::gif::GifEncoder::new(File::create(&path).unwrap());
        for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
            gif.encode_frame(image::Frame::new(image(color))).unwrap();
        }
        drop(gif);
        assert_eq!(
            AvatarFile::open(&path).unwrap().0.get_pixel(0, 0).0,
            [255, 0, 0]
        );
    }

    #[test]
    fn malformed_and_oversized_files_fail_before_rendering() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("avatar.png");
        assert!(AvatarFile::open(&path).is_err());
        for data in [&b""[..], b"not a PNG", b"\x89PNG\r\n\x1a\n"] {
            std::fs::write(&path, data).unwrap();
            assert!(AvatarFile::open(&path).is_err());
        }
        RgbImage::new(8193, 1).save(&path).unwrap();
        assert!(AvatarFile::open(&path).is_err());
        File::create(&path).unwrap().set_len(MAX_FILE + 1).unwrap();
        assert!(matches!(AvatarFile::open(&path), Err(TOO_LARGE)));
    }

    #[gpui::test]
    fn discard_invalidates_pending_crop_and_preserves_saved_preview(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        RgbImage::new(8, 8).save(&path).unwrap();
        let draft = Draft::open(&path, None).unwrap();
        let saved = crate::art::render_bitmap(DynamicImage::new_rgb8(8, 8));
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |app, cx| {
            app.rt = crate::runtime::Runtime::preview();
            app.rt.steam.id = Some(0x0110_0001_ffff_fffe);
            app.goto(crate::P::Showcase);
            app.begin_steam_editor(false, Tab::Avatar, cx);
            let revision = app.editor_revision();
            let state = &mut app.rt.decorations.editor.avatar;
            state.saved = Some(saved.clone());
            state.draft = Some(draft);
            assert_ne!(state.preview().unwrap().id, saved.id);
            let serial = state.begin(Phase::Cropping);
            assert!(app.current_avatar_job(revision, serial));
            app.rt.decorations.editor.avatar.discard(cx);
            assert!(!app.current_avatar_job(revision, serial));
            let state = &mut app.rt.decorations.editor.avatar;
            assert_ne!(serial, state.serial);
            assert!(!state.dirty() && state.phase == Phase::Idle);
            assert_eq!(state.preview().unwrap().id, saved.id);
            state.clear(cx);
            assert!(state.preview().is_none());
        });
    }
}
