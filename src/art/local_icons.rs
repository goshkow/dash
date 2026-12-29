//! Local games often have no catalog identity. Use the actual launch target as
//! the cache key and keep all file access and icon rasterization on GPUI's worker.
use gpui::{img, App, Asset, ImageCacheError, Img, ObjectFit, RenderImage, StyledImage, Window};
use std::{
    collections::VecDeque,
    fs,
    io::{BufReader, Read},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    },
    UI::WindowsAndMessaging::{
        DestroyIcon, DrawIconEx, PrivateExtractIconsW, DI_NORMAL, HICON, LR_DEFAULTCOLOR,
    },
};

const EDGE: u32 = 192;
const LIMIT: usize = 128;
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Source(Arc<Origin>);

#[derive(Debug, Eq, Hash, PartialEq)]
enum Origin {
    File(PathBuf),
    Package {
        root: PathBuf,
        aumid: String,
        cover: Option<PathBuf>,
    },
}

pub(crate) fn has_file(key: &str, slot: usize) -> bool {
    super::MEDIA.read().is_ok_and(|media| {
        media
            .get(key)
            .and_then(|files| files.get(slot))
            .is_some_and(Option::is_some)
    })
}

// This predicate also runs during layout. Do not query drive or file metadata here.
fn local_path(path: &Path) -> bool {
    matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && path.is_absolute()
        && path.file_name().is_some()
        && path.components().all(|part| match part {
            Component::ParentDir => false,
            Component::Normal(name) => name.to_str().is_some_and(|s| {
                !s.ends_with(['.', ' ']) && !s.contains([':', '"', '<', '>', '|', '*', '?', '\0'])
            }),
            _ => true,
        })
}

pub(crate) fn source(game: &crate::Game) -> Option<Source> {
    game.sources.iter().find_map(|launch| {
        let origin = match &launch.target {
            crate::Target::File(path)
                if path.extension()?.eq_ignore_ascii_case("exe") && local_path(path) =>
            {
                Origin::File(path.clone())
            }
            crate::Target::Xbox(id) if local_path(&launch.dir) && id.contains('!') => {
                let cover = super::local_files(game.key)
                    .and_then(|[cover, _, _]| cover)
                    .filter(|path| path.starts_with(&launch.dir));
                Origin::Package {
                    root: launch.dir.clone(),
                    aumid: id.clone(),
                    cover,
                }
            }
            _ => return None,
        };
        Some(Source(Arc::new(origin)))
    })
}

fn ordinary_file(path: &Path) -> Option<fs::File> {
    if !local_path(path) || !crate::install::is_local_folder(path.parent()?) {
        return None;
    }
    let ordinary = |meta: &fs::Metadata| {
        meta.is_file()
            && meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE) == 0
    };
    if !ordinary(&fs::symlink_metadata(path).ok()?) {
        return None;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    ordinary(&file.metadata().ok()?).then_some(file)
}

fn png(root: &Path, path: &Path) -> Option<image::DynamicImage> {
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    if !path.starts_with(root) || !path.extension()?.eq_ignore_ascii_case("png") {
        return None;
    }
    let file = ordinary_file(path)?;
    if !(1..=MAX_BYTES).contains(&file.metadata().ok()?.len()) {
        return None;
    }
    let mut reader = image::ImageReader::with_format(BufReader::new(file), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let bitmap = reader.decode().ok()?;
    if bitmap.width() != bitmap.height() || bitmap.width() < 16 {
        return None;
    }
    let rgba = if bitmap.width() > EDGE {
        bitmap.thumbnail(EDGE, EDGE)
    } else {
        bitmap
    }
    .into_rgba8();
    if rgba.pixels().all(|pixel| pixel[3] == 0) {
        return None;
    }
    Some(image::DynamicImage::ImageRgba8(rgba))
}

#[cfg(test)]
pub(crate) fn probe_icon(game: &crate::Game) -> Option<(u32, u32)> {
    let image = source(game)?.0.decode()?;
    Some((image.width(), image.height()))
}

impl Origin {
    fn decode(&self) -> Option<image::DynamicImage> {
        match self {
            Self::File(path) => {
                let mut file = ordinary_file(path)?;
                let mut signature = [0; 2];
                file.read_exact(&mut signature).ok()?;
                if signature != *b"MZ" {
                    return None;
                }
                extract(path).map(image::DynamicImage::ImageRgba8)
            }
            Self::Package { root, aumid, cover } => {
                let icon = crate::library::discovery::xbox_icon_path(root, aumid);
                let primary = icon.as_deref().and_then(|file| png(root, file));
                // Windows often ships only a 44 px taskbar glyph. The large
                // square tile is a better source on a high-DPI portrait card.
                if primary.as_ref().is_some_and(|im| im.width() >= EDGE) {
                    return primary;
                }
                let large = cover
                    .as_deref()
                    .filter(|&file| Some(file) != icon.as_deref())
                    .and_then(|file| png(root, file));
                if large.as_ref().map_or(0, |im| im.width())
                    > primary.as_ref().map_or(0, |im| im.width())
                {
                    large
                } else {
                    primary
                }
            }
        }
    }
}

// Win32 draws both legacy AND/XOR masks and newer premultiplied-alpha icons.
// The difference between white and black backgrounds is the transmitted light.
// Convert the black result back to straight RGBA before GPUI's BGRA conversion.
fn unblend(black: &[u8], white: &[u8]) -> [u8; 4] {
    let alpha = 255 - white[1].saturating_sub(black[1]);
    if alpha == 0 {
        return [0; 4];
    }
    let channel = |v: u8| {
        let a = u16::from(alpha);
        ((u16::from(v) * 255 + a / 2) / a).min(255) as u8
    };
    [
        channel(black[2]),
        channel(black[1]),
        channel(black[0]),
        alpha,
    ]
}

#[derive(Default)]
struct Drawing {
    icon: HICON,
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Drop for Drawing {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_null() && self.previous as isize != -1 {
                SelectObject(self.dc, self.previous);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.icon.is_null() {
                DestroyIcon(self.icon);
            }
        }
    }
}

fn extract(path: &Path) -> Option<image::RgbaImage> {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut draw = Drawing::default();
    let edge = EDGE as i32;
    let frame = (EDGE * EDGE * 4) as usize;
    // PrivateExtractIcons reads the first resource group. No Shell handlers,
    // process launch or desktop DC are involved.
    unsafe {
        let mut resource = 0;
        if PrivateExtractIconsW(
            wide.as_ptr(),
            0,
            edge,
            edge,
            &mut draw.icon,
            &mut resource,
            1,
            LR_DEFAULTCOLOR,
        ) != 1
            || draw.icon.is_null()
        {
            return None;
        }
        draw.dc = CreateCompatibleDC(null_mut());
        if draw.dc.is_null() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: edge,
                biHeight: -2 * edge,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        draw.bitmap = CreateDIBSection(draw.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if draw.bitmap.is_null() || bits.is_null() {
            return None;
        }
        draw.previous = SelectObject(draw.dc, draw.bitmap);
        if draw.previous.is_null() || draw.previous as isize == -1 {
            return None;
        }
        // A 32bpp, top-down DIB has exactly EDGE * 4 bytes in each row.
        let pixels = bits.cast::<u8>();
        pixels.write_bytes(0, frame);
        pixels.add(frame).write_bytes(255, frame);
        for top in [0, edge] {
            if DrawIconEx(
                draw.dc,
                0,
                top,
                draw.icon,
                edge,
                edge,
                0,
                null_mut(),
                DI_NORMAL,
            ) == 0
            {
                return None;
            }
        }
        if GdiFlush() == 0 {
            return None;
        }
        let (black, white) = std::slice::from_raw_parts(pixels, 2 * frame).split_at(frame);
        let mut output = image::RgbaImage::new(EDGE, EDGE);
        let mut visible = false;
        for ((target, b), w) in output
            .pixels_mut()
            .zip(black.chunks_exact(4))
            .zip(white.chunks_exact(4))
        {
            let pixel = unblend(b, w);
            visible |= pixel[3] != 0;
            *target = image::Rgba(pixel);
        }
        visible.then_some(output)
    }
}

struct Icon;
impl Asset for Icon {
    type Source = Source;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        key: Source,
        _: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        async move {
            key.0
                .decode()
                .map(super::render_bitmap)
                .ok_or_else(|| ImageCacheError::Asset("local-game-icon".into()))
        }
    }
}

struct Entry {
    source: Source,
    failed: Option<Instant>,
    image: Weak<RenderImage>,
}

impl Entry {
    fn evict(self, cx: &mut App) {
        if let Some(image) = self.image.upgrade() {
            cx.drop_image(image, None);
        }
        cx.remove_asset::<Icon>(&self.source);
    }
}

#[derive(Default)]
struct Recent {
    entries: VecDeque<Entry>,
    active: usize,
}
impl gpui::Global for Recent {}

impl Recent {
    fn take(&mut self, source: &Source) -> Entry {
        let index = self
            .entries
            .iter()
            .position(|entry| &entry.source == source);
        if index.is_none_or(|i| i >= self.active) {
            self.active += 1;
        }
        index
            .and_then(|i| self.entries.remove(i))
            .unwrap_or_else(|| Entry {
                source: source.clone(),
                failed: None,
                image: Weak::new(),
            })
    }

    // Removing a pending GPUI asset wakes all its viewers. Never evict a key
    // requested in the current draw, even on a grid larger than the warm cache.
    fn trim(&mut self) -> VecDeque<Entry> {
        let keep = std::mem::take(&mut self.active).max(LIMIT);
        if self.entries.len() > keep {
            self.entries.split_off(keep)
        } else {
            VecDeque::new()
        }
    }
}

pub(crate) fn clear(cx: &mut App) {
    if cx.try_global::<Recent>().is_some() {
        for entry in std::mem::take(cx.global_mut::<Recent>()).entries {
            entry.evict(cx);
        }
    }
}

pub(crate) fn load(
    source: &Source,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
    let recent = cx.default_global::<Recent>();
    let first = recent.active == 0;
    let mut entry = recent.take(source);
    if first {
        cx.defer(|cx| {
            for entry in cx.global_mut::<Recent>().trim() {
                entry.evict(cx);
            }
        });
    }
    if entry.failed.is_some_and(|when| when.elapsed() >= RETRY) {
        cx.remove_asset::<Icon>(source);
        entry.failed = None;
    }
    let result = window.use_asset::<Icon>(source, cx);
    match &result {
        Some(Ok(image)) => entry.image = Arc::downgrade(image),
        Some(Err(_)) => {
            entry.failed.get_or_insert_with(Instant::now);
        }
        None => {}
    }
    cx.global_mut::<Recent>().entries.push_front(entry);
    result
}

pub(crate) fn picture(game: &crate::Game, side: f32, radius: f32) -> Option<Img> {
    let source = source(game)?;
    let image = img(move |w: &mut Window, cx: &mut App| load(&source, w, cx));
    Some(super::framed(image, side, side, radius).object_fit(ObjectFit::Contain))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(target: crate::Target, dir: &Path) -> crate::Game {
        let mut game = crate::fixtures::library().remove(0);
        game.key = "custom";
        game.sources = vec![crate::model::Launch {
            target,
            dir: dir.to_owned(),
            bytes: 0,
        }];
        game
    }

    #[test]
    fn local_icon_identity_is_the_local_launch_target() {
        let file = |path: &str| {
            source(&game(
                crate::Target::File(path.into()),
                Path::new(r"C:\Games"),
            ))
        };
        let first = file(r"C:\Игры\First\Game.EXE").unwrap();
        let second = file(r"C:\Игры\Second\Game.EXE").unwrap();
        assert_ne!(first, second);
        assert_eq!(Some(first), file(r"C:\Игры\First\Game.EXE"));
        for invalid in [
            r"\\server\Games\Game.exe",
            r"\\?\C:\Games\Game.exe",
            r"C:\Games\..\Game.exe",
            r"C:\Games\Game.exe:other.exe",
            r"C:\Games\Game.bat",
            r"relative\Game.exe",
        ] {
            assert!(file(invalid).is_none());
        }
        let app = |id: &str| {
            source(&game(
                crate::Target::Xbox(id.into()),
                Path::new(r"C:\Package"),
            ))
        };
        assert_ne!(app("Family!Game").unwrap(), app("Family!Other").unwrap());
    }

    #[test]
    fn local_icon_recovers_straight_rgba_and_legacy_masks() {
        assert_eq!(unblend(&[0; 4], &[255; 4]), [0; 4]);
        assert_eq!(unblend(&[0; 4], &[0; 4]), [0, 0, 0, 255]);
        assert_eq!(unblend(&[7, 8, 9, 0], &[7, 8, 9, 0]), [9, 8, 7, 255]);
        assert_eq!(
            unblend(&[16, 32, 64, 0], &[143, 159, 191, 255]),
            [128, 64, 32, 128]
        );
    }

    #[test]
    fn local_icon_rasterizes_bundled_resource_and_rejects_bad_exe() {
        let dir = tempfile::tempdir().unwrap();
        let icon = dir.path().join("значок.ico");
        fs::write(&icon, include_bytes!("../../DASH.ico")).unwrap();
        let rgba = extract(&icon).expect("DrawIconEx should rasterize the bundled DASH icon");
        assert_eq!(rgba.dimensions(), (EDGE, EDGE));
        assert!(rgba.pixels().any(|pixel| pixel[3] != 0));
        let exe = dir.path().join("Game.exe");
        fs::write(&exe, b"not a program").unwrap();
        assert!(probe_icon(&game(crate::Target::File(exe), dir.path())).is_none());
    }

    fn package(root: &Path) -> crate::Game {
        fs::write(
            root.join("AppxManifest.xml"),
            r#"<Package xmlns:uap="urn:sample"><Applications>
                <Application Id="Other"><uap:VisualElements Square44x44Logo="Other.png"/></Application>
                <Application Id="Game"><uap:VisualElements Square44x44Logo="Game.png"/></Application>
            </Applications></Package>"#,
        )
        .unwrap();
        for (name, alpha) in [
            ("Other.png", 255),
            ("Game.png", 192),
            ("Game.targetsize-256_altform-unplated.png", 128),
        ] {
            image::RgbaImage::from_pixel(32, 32, image::Rgba([12, 34, 56, alpha]))
                .save(root.join(name))
                .unwrap();
        }
        game(crate::Target::Xbox("Family!Game".into()), root)
    }

    #[test]
    fn local_icon_loads_the_registered_app_and_preserves_alpha() {
        let dir = tempfile::tempdir().unwrap();
        let game = package(dir.path());
        let source = source(&game).unwrap();
        let bitmap = source.0.decode().unwrap().into_rgba8();
        assert_eq!(bitmap.get_pixel(0, 0).0, [12, 34, 56, 128]);
        let logo = dir.path().join("Game.png");
        assert!(png(&dir.path().join("elsewhere"), &logo).is_none());
        for (w, h, alpha) in [(16, 16, 0), (32, 16, 255), (2049, 2049, 255)] {
            image::RgbaImage::from_pixel(w, h, image::Rgba([1, 2, 3, alpha]))
                .save(&logo)
                .unwrap();
            assert!(png(dir.path(), &logo).is_none());
        }
    }

    #[test]
    fn local_icon_uses_a_larger_game_tile_instead_of_upscaling_the_taskbar_icon() {
        let dir = tempfile::tempdir().unwrap();
        let mut game = package(dir.path());
        let tile = dir.path().join("Large.png");
        image::RgbaImage::from_pixel(480, 480, image::Rgba([1, 2, 3, 255]))
            .save(&tile)
            .unwrap();
        game.key = super::super::register(
            "xbox-test-large-tile".into(),
            [Some(tile.clone()), None, None],
        );
        assert_eq!(probe_icon(&game), Some((EDGE, EDGE)));
        fs::write(&tile, b"not a PNG").unwrap();
        assert_eq!(probe_icon(&game), Some((32, 32)));
    }

    #[test]
    fn local_icon_cache_keeps_visible_keys_and_bounds_history() {
        let mut recent = Recent::default();
        let request = |recent: &mut Recent, index: usize| {
            let key = Source(Arc::new(Origin::File(format!("{index}.exe").into())));
            let entry = recent.take(&key);
            recent.entries.push_front(entry);
        };
        for index in 0..LIMIT + 3 {
            request(&mut recent, index);
            request(&mut recent, index);
        }
        assert_eq!(recent.active, LIMIT + 3);
        assert!(recent.trim().is_empty());
        request(&mut recent, 0);
        assert_eq!(recent.trim().len(), 3);
        assert_eq!(recent.entries.len(), LIMIT);
        assert_eq!(
            recent.entries[0].source.0.as_ref(),
            &Origin::File("0.exe".into())
        );
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn local_icon_gpui_shares_then_releases_and_reloads(cx: &mut gpui::TestAppContext) {
        use gpui::{div, prelude::*, Context};

        struct Tile(crate::Game, bool);
        impl Render for Tile {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().when(self.1, |row| {
                    row.child(picture(&self.0, 24., 0.).unwrap())
                        .child(picture(&self.0, 42., 0.).unwrap())
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let game = package(dir.path());
        let key = source(&game).unwrap();
        let window = cx.add_window(|_, _| Tile(game, true));
        cx.run_until_parked();
        let held = cx.update(|cx| {
            assert!(cx.has_asset::<Icon>(&key));
            let recent = cx.global::<Recent>();
            assert_eq!(recent.entries.len(), 1);
            recent.entries[0].image.clone()
        });
        window
            .update(cx, |tile, w, cx| {
                assert!(w.has_image_atlas_entry(&held.upgrade().unwrap()));
                tile.1 = false;
                clear(cx);
                clear(cx);
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        assert!(held.upgrade().is_none());
        cx.update(|cx| assert!(!cx.has_asset::<Icon>(&key)));
        window
            .update(cx, |tile, _, cx| {
                tile.1 = true;
                cx.notify();
            })
            .unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            let image = &cx.global::<Recent>().entries[0].image;
            assert!(image.upgrade().is_some() && !held.ptr_eq(image));
        });
    }
}
