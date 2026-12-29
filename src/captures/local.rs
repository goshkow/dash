//! Explicitly requested game snapshots. Only DASH owns this tree. The game
//! UID can contain file paths and launcher-specific separators, so only its
//! digest goes into the name. Session generations never enter the disk key.
use super::{
    info, local_path, Folder, Scope, BAD_ATTRIBUTES, MAX_BYTES, MAX_EDGE, MAX_ENTRIES, MAX_PIXELS,
    WRONG_OWNER,
};
use crate::install::{discard_open, rename_open};
use crate::Store;
use image::{codecs::png, ImageEncoder, RgbaImage};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, ErrorKind, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

pub(super) const UNAVAILABLE: &str = "Не удалось безопасно открыть папку снимков DASH.";
const SAVE_ERROR: &str = "Не удалось сохранить снимок DASH. Проверьте свободное место на диске.";
const SIZE_ERROR: &str = "Размер кадра превышает ограничения скриншотов DASH.";
const PREFIX: &str = ".dash-shot-";

fn stage(_stage: &'static str, _cause: impl std::fmt::Debug) -> &'static str {
    #[cfg(test)]
    eprintln!("capture failed during {_stage}: {_cause:?}");
    SAVE_ERROR
}

// Renaming via FileRenameInfo requests write access to the destination
// directory. Acquire a second handle before releasing the strict leaf guard.
// The folder now contains our exclusive file and cannot be replaced or deleted.
fn permit_publish(folder: &mut Folder) -> io::Result<()> {
    let dest = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
        )
        .open(&folder.path)?;
    if info(&dest)?.dwFileAttributes & (BAD_ATTRIBUTES | FILE_ATTRIBUTE_DIRECTORY)
        != FILE_ATTRIBUTE_DIRECTORY
        || !local_path(&dest, &folder.path)
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    let leaf = folder
        ._guards
        .last_mut()
        .ok_or(ErrorKind::PermissionDenied)?;
    *leaf = dest;
    Ok(())
}

pub(super) fn game_key(uid: &str) -> [u8; 32] {
    Sha256::digest(uid.as_bytes()).into()
}

fn suffix(scope: Scope) -> PathBuf {
    use std::fmt::Write as _;
    let mut key = String::with_capacity(64);
    for byte in scope.game {
        write!(&mut key, "{byte:02x}").unwrap();
    }
    Path::new("Screenshots")
        .join(scope.profile.to_string())
        .join(key)
}

pub(super) fn folder(root: &Path, scope: Scope, create: bool) -> io::Result<Folder> {
    if !scope.valid() || create && !scope.installed {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Folder::pinned(root, &suffix(scope), create)
}

// The same library entry can be launched through different stores. Tag each
// new file at capture time. Untagged legacy shots stay local even after a link.
pub(super) fn steam_app(name: &str) -> Option<u32> {
    let (id, _) = name.strip_prefix("DASH-S")?.split_once('-')?;
    id.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
    id.parse::<u32>().ok().filter(|n| *n > 0)
}

pub(super) fn source(name: &str) -> Store {
    if steam_app(name).is_some() {
        Store::Steam
    } else if name.starts_with("DASH-Epic-") {
        Store::Epic
    } else {
        Store::Local
    }
}

pub(super) fn screenshot_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("DASH-") else {
        return false;
    };
    let rest = match source(name) {
        Store::Local => rest,
        _ => rest.split_once('-').unwrap().1,
    };
    rest.strip_suffix(".png")
        .and_then(|s| s.rsplit_once('-'))
        .is_some_and(|(stamp, nonce)| {
            stamp.len() == 15
                && stamp.bytes().enumerate().all(|(i, b)| {
                    if i == 8 {
                        b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }
                })
                && nonce.len() == 16
                && nonce.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

// Keep an exclusive handle from creation through atomic publication. Failed
// writes only discard this handle, never a path which may have changed.
struct Pending {
    file: File,
    published: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.published {
            let _ = discard_open(&self.file);
        }
    }
}

impl Pending {
    fn create(folder: &Folder) -> Result<(Self, String), &'static str> {
        let tmp = tempfile::Builder::new()
            .prefix(PREFIX)
            .rand_bytes(16)
            .disable_cleanup(true)
            .make_in(&folder.path, |path| {
                OpenOptions::new()
                    .create_new(true)
                    .read(true)
                    .write(true)
                    .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
                    .share_mode(0)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(path)
            })
            .map_err(|e| stage("tempfile", e))?;
        let path = tmp.path().to_owned();
        let pending = Self {
            file: tmp.into_file(),
            published: false,
        };
        let nonce = path
            .file_name()
            .and_then(|v| v.to_str())
            .and_then(|n| n.strip_prefix(PREFIX))
            .ok_or(SAVE_ERROR)?;
        let now = jiff::Zoned::now();
        let stamp = now.strftime("%Y%m%d-%H%M%S");
        let name = format!("DASH-{stamp}-{nonce}.png");
        let data = info(&pending.file).map_err(|e| stage("new handle", e))?;
        if !screenshot_name(&name)
            || data.dwFileAttributes & (BAD_ATTRIBUTES | FILE_ATTRIBUTE_DIRECTORY) != 0
            || data.nNumberOfLinks != 1
            || path.parent() != Some(folder.path.as_path())
            || !local_path(&pending.file, &path)
        {
            return Err(UNAVAILABLE);
        }
        Ok((pending, name))
    }

    fn publish(
        mut self,
        folder: &mut Folder,
        name: &str,
        active: &std::sync::Weak<()>,
    ) -> Result<(), &'static str> {
        self.file.sync_all().map_err(|e| stage("sync", e))?;
        let data = info(&self.file).map_err(|e| stage("written handle", e))?;
        if !super::filename(name)
            || !name.to_ascii_lowercase().ends_with(".png")
            || data.nNumberOfLinks != 1
            || !(1..=MAX_BYTES).contains(&super::pair(data.nFileSizeHigh, data.nFileSizeLow))
        {
            return Err(stage(
                "file size or links",
                (data.nNumberOfLinks, data.nFileSizeLow),
            ));
        }
        // A dismissed overlay cancels an outstanding encoder. Claim the
        // final rename only after the slow encode and flush have finished.
        permit_publish(folder).map_err(|e| stage("lock for rename", e))?;
        let _commit = active.upgrade().ok_or(CANCELLED)?;
        rename_open(&self.file, &folder.path.join(name))
            .map_err(|_| stage("FileRenameInfo", io::Error::last_os_error()))?;
        self.published = true;
        Ok(())
    }
}

// Cap compressed output too, without allocating a second frame-sized buffer.
struct Limited<W> {
    file: W,
    remaining: u64,
}

impl<W: Write> Write for Limited<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() as u64 > self.remaining {
            return Err(io::Error::other(SIZE_ERROR));
        }
        let n = self.file.write(buf)?;
        self.remaining -= n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

const CANCELLED: &str = "Снимок отменён.";

pub(crate) fn save_for(
    scope: Scope,
    source: Store,
    image: RgbaImage,
    active: std::sync::Weak<()>,
) -> Result<(), &'static str> {
    encode(&crate::library::data_path(), scope, source, image, &active)
}

#[cfg(test)]
pub(super) fn write_image(root: &Path, scope: Scope, image: RgbaImage) -> Result<(), &'static str> {
    let permit = std::sync::Arc::new(());
    encode(
        root,
        scope,
        Store::Local,
        image,
        &std::sync::Arc::downgrade(&permit),
    )
}

fn encode(
    root: &Path,
    scope: Scope,
    source: Store,
    image: RgbaImage,
    active: &std::sync::Weak<()>,
) -> Result<(), &'static str> {
    if active.upgrade().is_none() {
        return Err(CANCELLED);
    }
    if !scope.valid() || !scope.installed {
        return Err(WRONG_OWNER);
    }
    let (w, h) = image.dimensions();
    let pixels = u64::from(w) * u64::from(h);
    if pixels == 0
        || pixels > MAX_PIXELS
        || w.max(h) > MAX_EDGE
        || image.as_raw().len() as u64 != pixels * 4
    {
        return Err(SIZE_ERROR);
    }
    let mut folder = folder(root, scope, true).map_err(|_| UNAVAILABLE)?;
    if fs::read_dir(&folder.path)
        .map_err(|_| UNAVAILABLE)?
        .take(MAX_ENTRIES)
        .count()
        >= MAX_ENTRIES
    {
        return Err("В альбоме слишком много файлов. Освободите место для новых снимков.");
    }
    let (pending, mut name) = Pending::create(&folder)?;
    match source {
        Store::Steam if scope.includes_steam() => name.insert_str(5, &format!("S{}-", scope.app)),
        Store::Steam => return Err(WRONG_OWNER),
        Store::Epic => name.insert_str(5, "Epic-"),
        Store::Local => (),
    }
    write_png(&pending.file, &image)?;
    pending.publish(&mut folder, &name, active)
}

pub(super) fn write_png(file: impl Write, image: &RgbaImage) -> Result<(), &'static str> {
    let (w, h) = image.dimensions();
    let mut writer = BufWriter::new(Limited {
        file,
        remaining: MAX_BYTES,
    });
    png::PngEncoder::new_with_quality(
        &mut writer,
        png::CompressionType::Fast,
        png::FilterType::Adaptive,
    )
    .write_image(image.as_raw(), w, h, image::ExtendedColorType::Rgba8)
    .map_err(|e| stage("png", e))?;
    writer.flush().map_err(|e| stage("flush", e))
}

// Export only to an existing local directory picked by the user. Reuse the
// exclusive handle and no-replace rename used for new captures. Never alter
// a Steam library entry or make an export appear as an original DASH shot.
pub(super) fn export_png(
    path: &Path,
    image: &RgbaImage,
    active: &std::sync::Weak<()>,
) -> Result<(), &'static str> {
    const DESTINATION: &str = "Выберите локальную папку вне галереи и папок Steam.";
    let parent = path.parent().ok_or(DESTINATION)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(DESTINATION)?;
    if !super::filename(name) || !name.to_ascii_lowercase().ends_with(".png") {
        return Err("Для копии выберите имя файла с расширением .png.");
    }
    let blocked = |dir: &Path| {
        dir.iter().any(|c| {
            c.to_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("userdata"))
        }) || dir.ancestors().any(|p| {
            p.as_os_str()
                .eq_ignore_ascii_case(crate::library::data_path().join("Screenshots").as_os_str())
        })
    };
    if blocked(parent) {
        return Err(DESTINATION);
    }
    let mut folder = Folder::pinned(parent, Path::new(""), false).map_err(|_| DESTINATION)?;
    if blocked(&folder.path) {
        return Err(DESTINATION);
    }
    if folder.path.join(name).try_exists().map_err(|_| DESTINATION)? {
        return Err("Этот файл уже существует. Выберите другое имя.");
    }
    let (pending, _) = Pending::create(&folder)?;
    write_png(&pending.file, image)?;
    pending.publish(&mut folder, name, active)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::captures::{bitmap, merged, tests::owner, PAGE_SIZE};
    use std::{
        fs::FileTimes,
        time::{Duration, UNIX_EPOCH},
    };

    fn frame() -> RgbaImage {
        RgbaImage::from_fn(11, 3, |x, y| image::Rgba([x as u8 * 10, y as u8, 201, 255]))
    }

    #[test]
    fn shared_game_keeps_each_captures_store_and_legacy_shots_are_local() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let scope = owner();
        let permit = std::sync::Arc::new(());
        let active = std::sync::Arc::downgrade(&permit);
        encode(root, scope, Store::Steam, frame(), &active).unwrap();
        encode(root, scope.local_only(), Store::Epic, frame(), &active).unwrap();
        write_image(root, scope, frame()).unwrap();
        assert!(encode(root, scope.local_only(), Store::Steam, frame(), &active).is_err());
        let rows = merged(None, root, scope, 0).unwrap().rows;
        assert_eq!(rows.len(), 3);
        for source in [Store::Steam, Store::Epic, Store::Local] {
            let row = rows.iter().find(|r| r.source() == source).unwrap();
            assert!(row.is_local());
            assert_eq!(
                row.steam_page().as_deref(),
                (source == Store::Steam).then_some("https://steamcommunity.com/app/730/images/")
            );
            assert_eq!(bitmap(root, row, true).unwrap().to_rgba8(), frame());
        }
        for other in [scope.local_only(), Scope { app: 42, ..scope }] {
            let rows = merged(None, root, other, 0).unwrap().rows;
            assert_eq!(rows.len(), 3);
            assert!(rows.iter().all(|r| r.steam_page().is_none()));
        }
        for name in [
            "DASH-S0-",
            "DASH-S+730-",
            "DASH-S4294967296-",
            "DASH-Epic-Epic-",
        ] {
            assert!(!screenshot_name(&format!(
                "{name}20260101-120000-0000000000000000.png"
            )));
        }
    }

    #[test]
    fn png_export_preserves_original_resolution_without_replacing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let scope = owner();
        let permit = std::sync::Arc::new(());
        let active = std::sync::Arc::downgrade(&permit);
        let pixels = RgbaImage::from_pixel(3840, 3, image::Rgba([99, 60, 10, 255]));
        write_image(root, scope, pixels.clone()).unwrap();
        let photo = merged(None, root, scope, 0).unwrap().rows.remove(0);
        assert_eq!(bitmap(root, &photo, true).unwrap().width(), 2560);
        let file = crate::captures::original(root, &photo).unwrap().0;
        let decoded = crate::captures::decode_original(file, true)
            .unwrap()
            .into_rgba8();
        let copy = root.join("Кадр.png");
        export_png(&copy, &decoded, &active).unwrap();
        assert!(export_png(&copy, &frame(), &active).is_err());
        assert_eq!(image::open(&copy).unwrap().to_rgba8(), pixels);
        for name in ["image.exe", "CON.png", "userdata\\shot.png"] {
            assert!(export_png(&root.join(name), &frame(), &active).is_err());
        }
        drop(permit);
        assert!(export_png(&root.join("cancel.png"), &frame(), &active).is_err());
        assert!(!root.join("cancel.png").exists());
    }

    #[test]
    fn closing_the_panel_during_a_write_discards_the_incomplete_image() {
        let tmp = tempfile::tempdir().unwrap();
        let dash = tmp.path().join("DashLauncher");
        let scope = owner().local_only();
        let mut dir = folder(&dash, scope, true).unwrap();
        let permit = std::sync::Arc::new(());
        let weak = std::sync::Arc::downgrade(&permit);
        let (mut pending, name) = Pending::create(&dir).unwrap();
        pending.file.write_all(b"test bytes").unwrap();
        drop(permit);
        assert_eq!(pending.publish(&mut dir, &name, &weak), Err(CANCELLED));
        assert_eq!(fs::read_dir(&dir.path).unwrap().count(), 0);
        assert_eq!(
            encode(&dash, scope, Store::Local, frame(), &weak),
            Err(CANCELLED)
        );
    }

    #[test]
    fn local_capture_survives_rescan_logout_and_uninstall_but_stays_in_its_profile_and_game() {
        let tmp = tempfile::tempdir().unwrap();
        let dash = tmp.path().join("DashLauncher");
        let scope = owner().local_only();
        assert!(!scope.includes_steam());
        assert!(merged(None, &dash, scope, 0).unwrap().rows.is_empty());
        assert!(!dash.exists());
        write_image(&dash, scope, frame()).unwrap();
        let reopened = Scope {
            installed: false,
            generation: 22,
            epic_generation: 33,
            ..scope
        };
        let photos = merged(None, &dash, reopened, 0).unwrap();
        assert_eq!(photos.total, 1);
        let photo = &photos.rows[0];
        assert!(photo.is_local());
        assert_eq!(bitmap(&dash, photo, true).unwrap().to_rgba8(), frame());
        assert_eq!(write_image(&dash, reopened, frame()), Err(WRONG_OWNER));
        for other in [
            Scope {
                profile: scope.profile + 1,
                ..scope
            },
            Scope {
                game: game_key("../steam:730"),
                ..scope
            },
        ] {
            assert_eq!(merged(None, &dash, other, 0).unwrap().total, 0);
            let mut swapped = photo.clone();
            swapped.scope = other;
            assert!(bitmap(&dash, &swapped, true).is_none());
            assert_eq!(suffix(other).components().count(), 3);
        }
        for invalid in [
            Scope {
                profile: 0,
                ..scope
            },
            Scope {
                synthetic: true,
                ..scope
            },
            Scope { user: 42, ..scope },
        ] {
            assert!(merged(None, &dash, invalid, 0).is_err());
            assert!(write_image(&dash, invalid, frame()).is_err());
        }
    }

    #[test]
    fn steam_and_dash_merge_before_paging_and_absent_steam_never_hides_local_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let scope = owner();
        let dash = tmp.path().join("DashLauncher");
        let steam = tmp.path().join("Steam");
        write_image(&dash, scope, frame()).unwrap();
        assert_eq!(merged(Some(&steam), &dash, scope, 0).unwrap().total, 1);
        let external = steam.join(r"userdata\42\760\remote\730\screenshots");
        fs::create_dir_all(&external).unwrap();
        let set_time = |path: &Path, seconds| {
            let file = OpenOptions::new().write(true).open(path).unwrap();
            file.set_times(
                FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)),
            )
            .unwrap();
        };
        let local = fs::read_dir(dash.join(suffix(scope)))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        set_time(&local, 1_600_000_003);
        for i in 0..PAGE_SIZE {
            let path = external.join(format!("shot-{i}.png"));
            frame().save(&path).unwrap();
            set_time(&path, 1_600_000_000 + i as u64 * 2);
        }
        let first = merged(Some(&steam), &dash, scope, 0).unwrap();
        let last = merged(Some(&steam), &dash, scope, 1).unwrap();
        assert_eq!(
            (first.total, first.rows.len(), first.more),
            (PAGE_SIZE + 1, PAGE_SIZE, true)
        );
        assert_eq!(
            first.rows.iter().position(|c| c.is_local()),
            Some(PAGE_SIZE - 2)
        );
        assert_eq!((last.rows.len(), last.more), (1, false));
        assert_eq!(last.rows[0].name, "shot-0.png");
        assert_eq!(
            merged(Some(&steam), &dash, scope.local_only(), 0)
                .unwrap()
                .total,
            1
        );
        assert_eq!(fs::read_dir(external).unwrap().count(), PAGE_SIZE);
    }

    #[test]
    fn unfinished_and_failed_publications_are_invisible_and_never_replace_existing_photos() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let scope = owner().local_only();
        write_image(root, scope, frame()).unwrap();
        let existing = merged(None, root, scope, 0).unwrap().rows.remove(0);
        let mut dir = folder(root, scope, true).unwrap();
        let (mut pending, _) = Pending::create(&dir).unwrap();
        let mut capped = Limited {
            file: &pending.file,
            remaining: 2,
        };
        assert!(capped.write_all(&[1, 2, 3]).is_err());
        pending.file.write_all(b"partial").unwrap();
        assert_eq!(merged(None, root, scope, 0).unwrap().total, 1);
        let permit = std::sync::Arc::new(());
        assert!(pending
            .publish(
                &mut dir,
                &existing.name,
                &std::sync::Arc::downgrade(&permit)
            )
            .is_err());
        assert_eq!(fs::read_dir(&dir.path).unwrap().count(), 1);
        assert_eq!(bitmap(root, &existing, true).unwrap().to_rgba8(), frame());
    }

    #[test]
    fn local_album_rejects_replaced_corrupt_oversize_and_linked_captures() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let scope = owner().local_only();
        for bad in [RgbaImage::new(0, 0), RgbaImage::new(MAX_EDGE + 1, 1)] {
            assert_eq!(write_image(root, scope, bad), Err(SIZE_ERROR));
        }
        let dir = root.join(suffix(scope));
        assert!(!dir.exists());
        write_image(root, scope, frame()).unwrap();
        let row = merged(None, root, scope, 0).unwrap().rows.remove(0);
        let path = dir.join(&row.name);
        fs::rename(&path, dir.join("old.png")).unwrap();
        fs::write(&path, b"broken").unwrap();
        assert!(bitmap(root, &row, true).is_none());
        let batch = merged(None, root, scope, 0).unwrap();
        assert_eq!(batch.total, 1);
        assert!(bitmap(root, &batch.rows[0], true).is_none());
        File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert_eq!(merged(None, root, scope, 0).unwrap().total, 0);
        frame().save(&path).unwrap();
        fs::hard_link(&path, root.join("elsewhere.png")).unwrap();
        assert_eq!(merged(None, root, scope, 0).unwrap().total, 0);
    }

    #[test]
    fn local_writes_reject_redirected_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("DashLauncher");
        let other = tmp.path().join("other");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&other).unwrap();
        match std::os::windows::fs::symlink_dir(&other, root.join("Screenshots")) {
            Ok(()) => {
                assert!(write_image(&root, owner().local_only(), frame()).is_err());
                assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
            }
            Err(e) if e.raw_os_error() == Some(1314) => (),
            Err(e) => panic!("test directory link failed: {e}"),
        }
    }
}
