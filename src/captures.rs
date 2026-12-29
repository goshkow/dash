//! One album for DASH captures and optional read-only Steam screenshots.
//! Never send file paths to GPUI's URL loader or write inside Steam userdata.
use crate::{art, library, native, Launcher, Store};
use gpui::{
    img, App, Asset, ImageCacheError, Img, ObjectFit, RenderImage, StyledImage, Window, WindowId,
};
use image::ImageDecoder;
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{self, BufReader, ErrorKind},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::Arc,
};
use windows_sys::Win32::Storage::FileSystem::*;

mod export;
pub(crate) mod gallery;
mod local;
pub(crate) use export::Export;
pub(crate) use local::save_for;

pub const PAGE_SIZE: usize = 12;
const MAX_ENTRIES: usize = 16_384;
const MAX_BYTES: u64 = 48 * 1024 * 1024;
const MAX_PIXELS: u64 = 24 * 1024 * 1024;
const MAX_EDGE: u32 = 8192;
const UNAVAILABLE: &str = "Не удалось безопасно открыть папку скриншотов Steam.";
const WRONG_OWNER: &str = "Не удалось подтвердить активный профиль DASH.";
const BAD_ATTRIBUTES: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Scope {
    user: u64,
    app: u32,
    generation: u64,
    epic_generation: u64,
    profile: u64,
    game: [u8; 32],
    installed: bool,
    #[cfg(any(test, feature = "previews"))]
    synthetic: bool,
}

impl Scope {
    pub(crate) fn includes_steam(self) -> bool {
        self.app != 0
    }

    pub(crate) fn local_only(self) -> Self {
        Self {
            user: 0,
            app: 0,
            ..self
        }
    }

    fn valid(self) -> bool {
        #[cfg(any(test, feature = "previews"))]
        if self.synthetic {
            return false;
        }
        self.profile != 0
            && if self.includes_steam() {
                dash_cm::is_person(self.user) && self.user == self.profile
            } else {
                self.user == 0
            }
    }
}

// A game can still have an album after uninstall. Only the authenticated Steam
// owner contributes Steam files. A suggested counterpart is not a license.
pub(crate) fn game_scope(app: &Launcher, i: usize) -> Option<Scope> {
    let game = app.games.get(i)?;
    let profile = app.rt.profile_key;
    // A background catalog refresh keeps the current owner. The pinned
    // profile, game and service generations still invalidate old pages.
    if app.demo
        || profile == 0
        || profile != app.rt.selected_profile_key()
        || game.uid.trim().is_empty()
        || !app.visible(game)
    {
        return None;
    }
    let steam = &app.rt.steam;
    let linked = game.steam != 0
        && app.region.includes(Store::Steam)
        && steam.id == Some(profile)
        && app.rt.user == profile
        && dash_cm::is_person(profile)
        && steam.connected()
        && !steam.licenses_changing
        && steam
            .games
            .as_ref()
            .is_some_and(|games| games.iter().any(|g| g.appid == game.steam));
    Some(Scope {
        user: if linked { profile } else { 0 },
        app: if linked { game.steam } else { 0 },
        generation: steam.generation,
        epic_generation: app.rt.egs.generation,
        profile,
        game: local::game_key(&game.uid),
        installed: game.available(None, true),
        #[cfg(any(test, feature = "previews"))]
        synthetic: false,
    })
}

#[derive(Clone, Copy, Hash, PartialEq, Eq, Debug, Default)]
struct Stamp {
    volume: u32,
    index: u64,
    modified: u64,
}

#[derive(Clone, Hash, PartialEq, Eq, Debug)]
pub struct Capture {
    scope: Scope,
    local: bool,
    name: String,
    stamp: Stamp,
    pub date: String,
    pub bytes: u64,
}

impl Capture {
    pub(crate) fn is_local(&self) -> bool {
        self.local
    }

    pub(crate) fn source(&self) -> Store {
        if self.local {
            local::source(&self.name)
        } else {
            Store::Steam
        }
    }

    pub(crate) fn steam_page(&self) -> Option<String> {
        if self.source() != Store::Steam || !self.scope.includes_steam() {
            return None;
        }
        let app = self.scope.app;
        if self.local && local::steam_app(&self.name) != Some(app) {
            return None;
        }
        let tab = if self.local { "images" } else { "screenshots" };
        Some(format!("https://steamcommunity.com/app/{app}/{tab}/"))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Batch {
    pub rows: Vec<Capture>,
    pub total: usize,
    pub more: bool,
}

fn info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The File owns this handle until after the synchronous call returns.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

fn final_local_path(file: &File) -> Option<String> {
    let mut path = vec![0u16; 32_768];
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            path.as_mut_ptr(),
            path.len() as u32,
            0,
        )
    } as usize;
    if len == 0 || len >= path.len() {
        return None;
    }
    String::from_utf16(&path[..len])
        .ok()?
        .strip_prefix(r"\\?\")
        .map(str::to_owned)
}

fn local_path(file: &File, expected: &Path) -> bool {
    let Some(expected) = expected.to_str() else {
        return false;
    };
    final_local_path(file).is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
}

fn verify_pinned_component(
    actual: &str,
    parent: &Path,
    expected: &Path,
    allow_short_name: bool,
) -> Option<PathBuf> {
    if expected
        .to_str()
        .is_some_and(|e| actual.eq_ignore_ascii_case(e))
    {
        return Some(expected.to_path_buf());
    }
    if !allow_short_name {
        return None;
    }
    let actual_path = Path::new(actual);
    let actual_parent = actual_path.parent()?.to_str()?;
    let expected_parent = parent.to_str()?;
    if !actual_parent.eq_ignore_ascii_case(expected_parent) {
        return None;
    }
    let leaf = actual_path.file_name()?.to_str()?;
    if leaf.is_empty() || leaf.contains(':') || leaf.ends_with(['.', ' ']) {
        return None;
    }
    Some(actual_path.to_path_buf())
}

struct Folder {
    path: PathBuf,
    // Pin every component without delete/write sharing while enumerating or
    // opening the final file. OPEN_REPARSE_POINT alone protects only the leaf.
    _guards: Vec<File>,
}

impl Folder {
    fn open(root: &Path, scope: Scope) -> io::Result<Self> {
        if !scope.valid() || !scope.includes_steam() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let suffix = PathBuf::from("userdata")
            .join((scope.user as u32).to_string())
            .join("760")
            .join("remote")
            .join(scope.app.to_string())
            .join("screenshots");
        Self::pinned(root, &suffix, false)
    }

    fn pinned(root: &Path, suffix: &Path, create: bool) -> io::Result<Self> {
        let deny = || io::Error::from(ErrorKind::PermissionDenied);
        let mut parts = root.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(deny());
        };
        let Prefix::Disk(letter) = prefix.kind() else {
            return Err(deny());
        };
        if !matches!(parts.next(), Some(Component::RootDir))
            || parts.as_path().as_os_str().is_empty()
        {
            return Err(deny());
        }
        let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
        if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
            return Err(deny());
        }
        let mut path = PathBuf::from(format!("{}:\\", letter as char));
        // The parent of the DASH data directory must already exist. Never
        // create the launcher root or its descendants until the parent is pinned.
        let root_depth = parts.clone().count();
        let mut guards = Vec::new();
        for (depth, part) in parts.chain(suffix.components()).enumerate() {
            let Component::Normal(name) = part else {
                return Err(deny());
            };
            let name = name.to_str().ok_or_else(deny)?;
            if name.contains(':') || name.ends_with(['.', ' ']) || guards.len() >= 64 {
                return Err(deny());
            }
            let parent = path.clone();
            path.push(name);
            let open = || {
                OpenOptions::new()
                    .access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
                    .share_mode(FILE_SHARE_READ)
                    .custom_flags(
                        FILE_FLAG_BACKUP_SEMANTICS
                            | FILE_FLAG_OPEN_REPARSE_POINT
                            | FILE_FLAG_OPEN_NO_RECALL,
                    )
                    .open(&path)
            };
            let dir = match open() {
                Err(e) if create && depth + 1 >= root_depth && e.kind() == ErrorKind::NotFound => {
                    if let Err(e) = fs::create_dir(&path) {
                        if e.kind() != ErrorKind::AlreadyExists {
                            return Err(e);
                        }
                    }
                    open()?
                }
                result => result?,
            };
            if info(&dir)?.dwFileAttributes & (BAD_ATTRIBUTES | FILE_ATTRIBUTE_DIRECTORY)
                != FILE_ATTRIBUTE_DIRECTORY
            {
                return Err(deny());
            }
            let actual = final_local_path(&dir).ok_or_else(deny)?;
            path = verify_pinned_component(&actual, &parent, &path, depth < root_depth)
                .ok_or_else(deny)?;
            guards.push(dir);
        }
        if !guards.last().is_some_and(|file| local_path(file, &path)) {
            return Err(deny());
        }
        Ok(Self {
            path,
            _guards: guards,
        })
    }

    fn file(&self, name: &str, pixels: bool) -> Option<(File, Stamp, u64)> {
        if !filename(name) {
            return None;
        }
        let path = self.path.join(name);
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | if pixels { FILE_READ_DATA } else { 0 })
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL)
            .open(&path)
            .ok()?;
        let data = info(&file).ok()?;
        let bytes = pair(data.nFileSizeHigh, data.nFileSizeLow);
        if data.dwFileAttributes & (BAD_ATTRIBUTES | FILE_ATTRIBUTE_DIRECTORY) != 0
            || data.nNumberOfLinks != 1
            || !(1..=MAX_BYTES).contains(&bytes)
            || (pixels && !local_path(&file, &path))
        {
            return None;
        }
        let stamp = Stamp {
            volume: data.dwVolumeSerialNumber,
            index: pair(data.nFileIndexHigh, data.nFileIndexLow),
            modified: pair(
                data.ftLastWriteTime.dwHighDateTime,
                data.ftLastWriteTime.dwLowDateTime,
            ),
        };
        Some((file, stamp, bytes))
    }
}

fn pair(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

fn filename(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty()
        || stem.starts_with('.')
        || stem.ends_with(['.', ' '])
        || name.contains(['/', '\\', ':', '\0'])
        || name.len() > 768
    {
        return false;
    }
    let device = stem
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        device.as_str(),
        "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
    ) || device
        .strip_prefix("COM")
        .or_else(|| device.strip_prefix("LPT"))
        .is_some_and(|s| {
            matches!(
                s,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    {
        return false;
    }
    matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png")
}

fn date(modified: u64) -> String {
    // Windows FILETIME counts 100 ns ticks since 1601.
    let seconds = (modified / 10_000_000) as i64 - 11_644_473_600;
    jiff::Timestamp::from_second(seconds)
        .ok()
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%d.%m.%Y %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn list(scope: Scope, page: usize) -> Result<Batch, &'static str> {
    if !scope.valid() {
        return Err(WRONG_OWNER);
    }
    let steam = scope
        .includes_steam()
        .then(native::registered_steam_folder)
        .flatten();
    merged(steam.as_deref(), &library::data_path(), scope, page)
}

fn merged(
    steam: Option<&Path>,
    dash: &Path,
    scope: Scope,
    page: usize,
) -> Result<Batch, &'static str> {
    if !scope.valid() {
        return Err(WRONG_OWNER);
    }
    let local = read_rows(dash, scope, true);
    let external = match steam.filter(|_| scope.includes_steam()) {
        Some(root) => read_rows(root, scope, false),
        None => Ok(Vec::new()),
    };
    // One disconnected drive must not hide the other album. If no photos
    // could be shown, distinguish inaccessible folders from an empty album.
    let mut rows = match (local, external) {
        (Ok(mut ours), Ok(theirs)) => {
            ours.extend(theirs);
            ours
        }
        (Ok(rows), Err(_)) | (Err(_), Ok(rows)) if !rows.is_empty() => rows,
        (Err(e), _) | (_, Err(e)) => return Err(e),
    };
    sort_rows(&mut rows);
    Ok(paginate(rows, page))
}

#[cfg(test)]
fn enumerate(root: &Path, scope: Scope, page: usize) -> Result<Batch, &'static str> {
    let mut rows = read_rows(root, scope, false)?;
    sort_rows(&mut rows);
    Ok(paginate(rows, page))
}

fn read_rows(root: &Path, scope: Scope, local: bool) -> Result<Vec<Capture>, &'static str> {
    let folder = if local {
        local::folder(root, scope, false)
    } else {
        Folder::open(root, scope)
    };
    let error = if local {
        local::UNAVAILABLE
    } else {
        UNAVAILABLE
    };
    let folder = match folder {
        Ok(folder) => folder,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(error),
    };
    let mut rows = Vec::new();
    for (n, entry) in fs::read_dir(&folder.path).map_err(|_| error)?.enumerate() {
        if n >= MAX_ENTRIES {
            return Err("В этой папке слишком много файлов для просмотра.");
        }
        let entry = entry.map_err(|_| error)?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !filename(&name)
            || (local && !local::screenshot_name(&name))
            || !entry
                .metadata()
                .is_ok_and(|m| m.is_file() && m.file_attributes() & BAD_ATTRIBUTES == 0)
        {
            continue;
        }
        let Some((_, stamp, bytes)) = folder.file(&name, false) else {
            continue;
        };
        rows.push(Capture {
            scope,
            local,
            name,
            stamp,
            date: String::new(),
            bytes,
        });
    }
    Ok(rows)
}

fn sort_rows(rows: &mut [Capture]) {
    rows.sort_unstable_by(|a, b| {
        b.stamp
            .modified
            .cmp(&a.stamp.modified)
            .then_with(|| b.name.cmp(&a.name))
            .then_with(|| b.local.cmp(&a.local))
    });
}

fn paginate(rows: Vec<Capture>, page: usize) -> Batch {
    let total = rows.len();
    let start = page.saturating_mul(PAGE_SIZE).min(total);
    let mut rows: Vec<_> = rows.into_iter().skip(start).take(PAGE_SIZE).collect();
    for row in &mut rows {
        row.date = date(row.stamp.modified);
    }
    Batch {
        total,
        more: start + rows.len() < total,
        rows,
    }
}

fn original(root: &Path, capture: &Capture) -> Option<(File, PathBuf)> {
    let folder = if capture.local {
        if !local::screenshot_name(&capture.name) {
            return None;
        }
        local::folder(root, capture.scope, false)
    } else {
        Folder::open(root, capture.scope)
    }
    .ok()?;
    let (file, stamp, bytes) = folder.file(&capture.name, true)?;
    if capture.stamp != stamp || capture.bytes != bytes {
        return None;
    }
    Some((file, folder.path.join(&capture.name)))
}

fn decode_original(file: File, local: bool) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    if reader.format() != Some(image::ImageFormat::Png)
        && (local || reader.format() != Some(image::ImageFormat::Jpeg))
    {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > MAX_PIXELS
        || decoder.total_bytes() > 96 * 1024 * 1024
    {
        return None;
    }
    image::DynamicImage::from_decoder(decoder).ok()
}

fn bitmap(root: &Path, capture: &Capture, full: bool) -> Option<image::DynamicImage> {
    let image = decode_original(original(root, capture)?.0, capture.local)?;
    let edge = if full { 2560 } else { 512 };
    Some(if image.width().max(image.height()) > edge {
        image.thumbnail(edge, edge)
    } else {
        image
    })
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    // GPUI caches assets at app level. The same file displayed by two
    // windows must have two distinct lifetimes, including pending decodes.
    window: WindowId,
    capture: Capture,
    full: bool,
}
struct Photo;
static DECODE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

impl Asset for Photo {
    type Source = Key;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;
    fn load(
        key: Key,
        _: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        async move {
            let fail = || ImageCacheError::Asset("screenshot".into());
            let _slot = DECODE.acquire().await.map_err(|_| fail())?;
            if !key.capture.scope.valid() {
                return Err(fail());
            }
            let root = if key.capture.local {
                library::data_path()
            } else {
                native::registered_steam_folder().ok_or_else(fail)?
            };
            std::panic::catch_unwind(|| {
                bitmap(&root, &key.capture, key.full).map(art::render_bitmap)
            })
            .ok()
            .flatten()
            .ok_or_else(fail)
        }
    }
}

#[derive(Default)]
struct Recent(HashMap<WindowId, VecDeque<Key>>);
impl gpui::Global for Recent {}

impl Recent {
    fn touch(&mut self, key: &Key) -> VecDeque<Key> {
        let queue = self.0.entry(key.window).or_default();
        let mut expired = VecDeque::new();
        if queue
            .front()
            .is_some_and(|k| k.capture.scope != key.capture.scope)
        {
            std::mem::swap(queue, &mut expired);
        } else if let Some(i) = queue.iter().position(|k| k == key) {
            queue.remove(i);
        }
        queue.push_back(key.clone());
        let cap = if key.full { 2 } else { PAGE_SIZE * 2 };
        if queue.iter().filter(|k| k.full == key.full).count() > cap {
            if let Some(i) = queue.iter().position(|k| k.full == key.full) {
                expired.extend(queue.remove(i));
            }
        }
        expired
    }
}

fn drain(id: WindowId, cx: &mut App) -> VecDeque<Key> {
    if !cx
        .try_global::<Recent>()
        .is_some_and(|r| r.0.contains_key(&id))
    {
        return VecDeque::new();
    }
    cx.global_mut::<Recent>().0.remove(&id).unwrap_or_default()
}

fn remember(key: &Key, cx: &mut App) -> VecDeque<Key> {
    if cx.try_global::<Recent>().is_none() {
        // One observer for the app. A destroyed window has already released
        // its atlas, but the app still owns any pending or decoded assets.
        cx.on_window_closed(|cx, id| {
            for key in drain(id, cx) {
                cx.remove_asset::<Photo>(&key);
            }
        })
        .detach();
    }
    cx.default_global::<Recent>().touch(key)
}

fn evict(key: &Key, window: &mut Window, cx: &mut App) {
    if let Some(Ok(image)) = window.get_asset::<Photo>(key, cx) {
        let _ = window.drop_image(image);
    }
    cx.remove_asset::<Photo>(key);
}

pub(crate) fn clear(window: &mut Window, cx: &mut App) {
    for key in drain(window.window_handle().window_id(), cx) {
        evict(&key, window, cx);
    }
}

fn use_photo(
    capture: &Capture,
    full: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<<Photo as Asset>::Output> {
    let key = Key {
        window: window.window_handle().window_id(),
        capture: capture.clone(),
        full,
    };
    for old in remember(&key, cx) {
        evict(&old, window, cx);
    }
    window.use_asset::<Photo>(&key, cx)
}

pub(crate) fn preview_pending(capture: &Capture, window: &mut Window, cx: &mut App) -> bool {
    use_photo(capture, true, window, cx).is_none()
}

fn photo(capture: &Capture, full: bool) -> Img {
    let capture = capture.clone();
    img(move |window: &mut Window, cx: &mut App| use_photo(&capture, full, window, cx))
}

pub fn thumbnail(capture: &Capture, w: f32, h: f32, radius: f32) -> Img {
    art::framed(photo(capture, false), w, h, radius)
}
pub fn preview(capture: &Capture, w: f32, h: f32, radius: f32) -> Img {
    art::framed(photo(capture, true), w, h, radius).object_fit(ObjectFit::Contain)
}

#[cfg(any(test, feature = "previews"))]
pub(crate) fn fixture_scope(app: &Launcher, appid: u32) -> Scope {
    Scope {
        user: app.rt.user,
        app: appid,
        profile: app.rt.profile_key,
        generation: app.rt.steam.generation,
        epic_generation: app.rt.egs.generation,
        game: local::game_key("preview"),
        installed: true,
        synthetic: true,
    }
}

#[cfg(any(test, feature = "previews"))]
pub(crate) fn fixture_batch(scope: Scope, page: usize) -> Batch {
    let rows = (0..17_u64)
        .map(|i| Capture {
            scope,
            local: !scope.includes_steam() || i % 2 == 0,
            name: if scope.includes_steam() && i % 2 == 0 {
                format!("DASH-S{}-20260101-120000-0000000000000000.png", scope.app)
            } else {
                String::new()
            },
            stamp: Stamp {
                modified: (11_644_473_600 + 1_767_000_000 - 86400 * i) * 10_000_000,
                ..Default::default()
            },
            date: String::new(),
            bytes: 1_300_000 + i * 62_430,
        })
        .collect();
    paginate(rows, page)
}

#[cfg(test)]
pub(crate) fn assert_native_roundtrip(image: image::RgbaImage) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("DashLauncher");
    let scope = tests::owner().local_only();
    local::write_image(&dir, scope, image.clone()).unwrap();
    let album = merged(None, &dir, scope, 0).unwrap();
    assert_eq!(album.total, 1);
    let read = bitmap(&dir, &album.rows[0], true).unwrap().to_rgba8();
    assert_eq!(read.dimensions(), image.dimensions());
    assert!(
        read.as_raw() == image.as_raw(),
        "PNG pixels differ from captured game frame"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, RgbaImage};

    pub(super) fn owner() -> Scope {
        Scope {
            user: 0x0110_0001_0000_002a,
            app: 730,
            generation: 1,
            epic_generation: 2,
            profile: 0x0110_0001_0000_002a,
            game: local::game_key("steam:730"),
            installed: true,
            synthetic: false,
        }
    }

    fn folder(root: &Path, user: u32, app: u32) -> PathBuf {
        let path = root.join(format!(r"userdata\{user}\760\remote\{app}\screenshots"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn only_the_requested_identity_and_app_are_enumerated() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let scope = owner();
        let image = RgbaImage::new(4, 4);
        image
            .save(folder(root, 43, 730).join("other-account.png"))
            .unwrap();
        image
            .save(folder(root, 42, 440).join("other-game.png"))
            .unwrap();
        assert_eq!(enumerate(root, scope, 0).unwrap().total, 0);
        let ours = folder(root, 42, 730);
        let thumbs = ours.join("thumbnails");
        fs::create_dir(&thumbs).unwrap();
        image.save(thumbs.join("duplicate.png")).unwrap();
        image.save(ours.join("own.png")).unwrap();
        fs::write(ours.join("ignored.txt"), b"text").unwrap();
        fs::write(ours.join("empty.jpg"), []).unwrap();
        let result = enumerate(root, scope, 0).unwrap();
        assert_eq!(result.total, 1);
        assert_eq!(result.rows[0].name, "own.png");
        assert_eq!(result.rows[0].date.len(), 16);
        assert!(!result.more);
        assert!(Folder::open(root, Scope { user: 42, ..scope }).is_err());
        assert!(Folder::open(root, Scope { app: 0, ..scope }).is_err());
        assert!(Folder::open(
            root,
            Scope {
                synthetic: true,
                ..scope
            }
        )
        .is_err());
    }

    #[test]
    fn reject_replaced_hardlinked_and_malformed_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = folder(root, 42, 730);
        let screen = dir.join("shot.PNG");
        RgbaImage::new(800, 450).save(&screen).unwrap();
        let batch = enumerate(root, owner(), 0).unwrap();
        let c = &batch.rows[0];
        assert_eq!(bitmap(root, c, false).unwrap().dimensions(), (512, 288));
        assert_eq!(bitmap(root, c, true).unwrap().dimensions(), (800, 450));
        fs::rename(&screen, dir.join("old.txt")).unwrap();
        RgbaImage::new(800, 450).save(&screen).unwrap();
        assert!(bitmap(root, c, true).is_none());
        let target = folder(root, 43, 730).join("linked.png");
        fs::hard_link(&screen, &target).unwrap();
        assert_eq!(enumerate(root, owner(), 0).unwrap().total, 0);
        File::create(dir.join("oversize.jpg"))
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        RgbaImage::new(8193, 1)
            .save(dir.join("too-wide.png"))
            .unwrap();
        fs::write(dir.join("corrupt.jpg"), b"not an image").unwrap();
        let invalid = enumerate(root, owner(), 0).unwrap();
        assert_eq!(invalid.total, 2);
        for c in &invalid.rows {
            assert!(bitmap(root, c, false).is_none());
        }
    }

    #[test]
    fn nested_and_unsafe_paths_are_not_allowed() {
        for name in [
            r"..\other\photo.jpg",
            "../photo.png",
            "CON.jpg",
            "Lpt1.jpg",
            "f.jpg:stream.png",
            "one.gif",
            "x .jpg",
        ] {
            assert!(!filename(name));
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        assert!(Folder::open(Path::new(r"\\example.invalid\share\Steam"), owner()).is_err());
        assert!(Folder::open(&root.join(".."), owner()).is_err());
        let other = folder(root, 43, 730);
        RgbaImage::new(5, 5).save(other.join("other.png")).unwrap();
        let users = root.join("userdata");
        // Creating symbolic links requires Developer Mode on some Windows hosts.
        match std::os::windows::fs::symlink_dir(users.join("43"), users.join("42")) {
            Ok(()) => assert!(Folder::open(root, owner()).is_err()),
            Err(e) if e.raw_os_error() == Some(1314) => (),
            Err(e) => panic!("test directory link failed: {e}"),
        }
    }

    #[test]
    fn paging_and_gpu_keys_are_bounded_and_owner_specific() {
        let scope = owner();
        let first = fixture_batch(scope, 0);
        let next = fixture_batch(scope, 1);
        assert_eq!((first.total, first.rows.len(), first.more), (17, 12, true));
        assert_eq!((next.total, next.rows.len(), next.more), (17, 5, false));
        assert!(fixture_batch(scope, usize::MAX).rows.is_empty());
        let mut key = Key {
            window: WindowId::from(1u64),
            capture: first.rows[0].clone(),
            full: true,
        };
        let mut cache = Recent::default();
        let overlay = Key {
            window: WindowId::from(2u64),
            ..key.clone()
        };
        assert!(cache.touch(&overlay).is_empty());
        for n in 0..36 {
            key.capture.stamp.index = n;
            for full in [false, true] {
                key.full = full;
                assert!(cache.touch(&key).iter().all(|k| k.window == key.window));
            }
        }
        assert_eq!(cache.0[&key.window].len(), PAGE_SIZE * 2 + 2);
        assert!(cache.touch(&key).is_empty());
        key.capture.scope.generation += 1;
        assert_eq!(cache.touch(&key).len(), PAGE_SIZE * 2 + 2);
        assert_eq!(cache.0[&key.window].len(), 1);
        assert_eq!(cache.0[&overlay.window].len(), 1);
        assert!(cache.0[&overlay.window].contains(&overlay));
    }

    #[gpui::test]
    fn clearing_and_closing_windows_drop_only_their_own_decodes(cx: &mut gpui::TestAppContext) {
        let desktop = cx.add_window(|_, _| gpui::Empty);
        let overlay = cx.add_window(|_, _| gpui::Empty);
        let scope = Scope {
            synthetic: true,
            ..owner()
        };
        let left = Key {
            window: desktop.window_id(),
            capture: fixture_batch(scope, 0).rows[0].clone(),
            full: false,
        };
        let right = Key {
            window: overlay.window_id(),
            ..left.clone()
        };
        cx.update(|cx| {
            for key in [&left, &right] {
                assert!(remember(key, cx).is_empty());
                let _ = cx.fetch_asset::<Photo>(key);
                assert!(cx.has_asset::<Photo>(key));
            }
        });
        desktop.update(cx, |_, w, cx| clear(w, cx)).unwrap();
        cx.update(|cx| {
            assert!(!cx.has_asset::<Photo>(&left));
            assert!(cx.has_asset::<Photo>(&right));
            assert_eq!(cx.global::<Recent>().0.len(), 1);
        });
        // Simulate native destruction without the explicit overlay close path.
        overlay.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.run_until_parked();
        cx.update(|cx| {
            assert!(!cx.has_asset::<Photo>(&right));
            assert!(cx.global::<Recent>().0.is_empty());
        });
    }

    #[test]
    fn gallery_rejects_replaced_owner_and_mixed_batches() {
        let old = Scope {
            synthetic: true,
            ..owner()
        };
        let new = Scope {
            generation: old.generation + 1,
            ..old
        };
        let mut gallery = gallery::Gallery::default();
        gallery.owner = Some(old);
        let token = gallery.begin(0, Some(1));
        gallery.owner = Some(new);
        assert!(!gallery.finish(&token, Ok(Batch::default())));
        assert!(gallery.selected.is_none());
        let token = gallery.begin(0, None);
        let mut mixed = fixture_batch(new, 0);
        mixed.rows[3].scope = old;
        assert!(!gallery.finish(&token, Ok(mixed)));
        let token = gallery.begin(0, None);
        assert!(gallery.finish(&token, Ok(fixture_batch(new, 0))));
    }

    #[test]
    fn verify_pinned_component_handles_short_names_and_rejects_redirections() {
        assert_eq!(
            verify_pinned_component(
                r"C:\Users\runneradmin",
                Path::new(r"C:\Users"),
                Path::new(r"C:\Users\runneradmin"),
                false,
            ),
            Some(PathBuf::from(r"C:\Users\runneradmin"))
        );
        assert_eq!(
            verify_pinned_component(
                r"C:\Users\runneradmin",
                Path::new(r"C:\Users"),
                Path::new(r"C:\Users\RUNNER~1"),
                true,
            ),
            Some(PathBuf::from(r"C:\Users\runneradmin"))
        );
        assert_eq!(
            verify_pinned_component(
                r"C:\Program Files",
                Path::new(r"C:\"),
                Path::new(r"C:\PROGRA~1"),
                true,
            ),
            Some(PathBuf::from(r"C:\Program Files"))
        );
        assert_eq!(
            verify_pinned_component(
                r"C:\Users\runneradmin",
                Path::new(r"C:\Users"),
                Path::new(r"C:\Users\RUNNER~1"),
                false,
            ),
            None
        );
        assert_eq!(
            verify_pinned_component(
                r"C:\real\foo",
                Path::new(r"X:\"),
                Path::new(r"X:\foo"),
                true,
            ),
            None
        );
        assert_eq!(
            verify_pinned_component(
                r"C:\sub\foo",
                Path::new(r"C:\"),
                Path::new(r"C:\foo"),
                true,
            ),
            None
        );
        assert_eq!(
            verify_pinned_component(
                r"UNC\server\share\dir",
                Path::new(r"C:\"),
                Path::new(r"C:\dir"),
                true,
            ),
            None
        );
    }
}
