use super::{shell, Binding, Job, Result, Ticket, INVALID};
use crate::{install, library, Target};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Cursor, ErrorKind, Read, Seek, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
    sync::LazyLock,
};
use windows_sys::Win32::Storage::FileSystem::*;

const DISK: &str = "Не удалось записать ярлык DASH. Проверьте доступ к рабочему столу.";
const ICON: &str = "Не удалось подготовить значок ярлыка. Выберите другое изображение.";
const LINK_LIMIT: u64 = 128 * 1024;
const INDEX_LIMIT: u64 = 4 * 1024 * 1024;
const INDEX: &str = "desktop-links.json";

type Reply = async_channel::Sender<Result<&'static str>>;

// Keep Shell COM on its own STA and preserve the order of icon changes.
pub(super) fn submit(job: Job) -> async_channel::Receiver<Result<&'static str>> {
    static QUEUE: LazyLock<async_channel::Sender<(Job, Reply)>> = LazyLock::new(|| {
        let (tx, rx) = async_channel::bounded::<(Job, Reply)>(16);
        let _ = std::thread::Builder::new()
            .name("dash-shortcuts".into())
            .spawn(move || {
                while let Ok((job, reply)) = rx.recv_blocking() {
                    let _ = reply.try_send(write(job));
                }
            });
        tx
    });
    let (tx, rx) = async_channel::bounded(1);
    if QUEUE.try_send((job, tx.clone())).is_err() {
        let _ = tx.try_send(Err("Не удалось обновить ярлык. Повторите попытку."));
    }
    rx
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    ticket: Ticket,
    binding: Binding,
    name: String,
    stamp: Stamp,
}

#[derive(Serialize, Deserialize)]
struct Stamp {
    file: [u32; 3],
    digest: [u8; 32],
}

fn root() -> Result<PathBuf> {
    let root = library::data_path();
    if !install::is_local_folder(&root) {
        return Err(DISK);
    }
    Ok(root)
}

fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| DISK)?;
    let info = install::file_info(&file).map_err(|_| DISK)?;
    if info.nNumberOfLinks != 1 || info.nFileSizeHigh != 0 || info.nFileSizeLow as u64 > limit {
        return Err(DISK);
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| DISK)?;
    if bytes.len() as u64 > limit {
        return Err(DISK);
    }
    Ok(bytes)
}

fn receipts(root: &Path) -> Result<Vec<Receipt>> {
    let path = root.join(INDEX);
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err(DISK),
        Ok(_) => serde_json::from_slice(&read(&path, INDEX_LIMIT)?).map_err(|_| DISK),
    }
}

// Only an explicit creation request may authorize another target or replace
// a missing/edited link with a separate, newly named shortcut.
fn next_ticket(job: &Job, previous: Option<&Receipt>, owned: bool) -> Result<Ticket> {
    match previous {
        Some(row) if owned && row.binding == job.binding && row.ticket.0 != 0 => Ok(row.ticket),
        _ if job.create => Ticket::new(),
        _ => Err(INVALID),
    }
}

fn name(title: &str, number: usize) -> String {
    let clean: String = title
        .chars()
        .filter(|&c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .map(|c| if r#"\/:*?"<>|"#.contains(c) { ' ' } else { c })
        .take(70)
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    let suffix = if number == 0 {
        String::new()
    } else {
        format!(" ({})", number + 1)
    };
    let candidate = format!("{clean}{suffix} (DASH).lnk");
    if clean.is_empty() || !valid_name(&candidate) {
        format!("Игра{suffix} (DASH).lnk")
    } else {
        candidate
    }
}

fn valid_name(name: &str) -> bool {
    name.ends_with(" (DASH).lnk")
        && !name.contains(['/', '\\'])
        && name.encode_utf16().count() <= 180
        && install::relative(name).is_ok()
}

// The known Desktop may be redirected into a local OneDrive folder. Allow
// Cloud Files tags, but never a path redirection (junction, mount or symlink).
fn cloud_entry(file: &File) -> bool {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileAttributeTagInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    };
    ok != 0 && info.ReparseTag & !0xf000 == 0x9000001a
}

fn desktop() -> Result<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    let path = shell::desktop()?;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(DISK);
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(DISK);
    };
    let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
    if !path.is_absolute()
        || !matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3)
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(DISK);
    }
    for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = fs::symlink_metadata(dir).map_err(|_| DISK)?;
        if !meta.is_dir() {
            return Err(DISK);
        }
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            let file = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(dir)
                .map_err(|_| DISK)?;
            if !cloud_entry(&file) {
                return Err(DISK);
            }
        }
    }
    Ok(path)
}

fn identity(file: &File) -> Result<[u32; 3]> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.nNumberOfLinks != 1
        || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
        || info.dwFileAttributes
            & (FILE_ATTRIBUTE_DIRECTORY
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                | FILE_ATTRIBUTE_RECALL_ON_OPEN)
            != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && !cloud_entry(file))
    {
        return Err(INVALID);
    }
    Ok([
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ])
}

// Check identity before reading raw bytes. Keep the very same exclusive handle
// until the update and receipt commit finish. A matching title proves nothing.
fn verified(path: &Path, stamp: &Stamp, edit: bool) -> Result<(File, Vec<u8>)> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(edit)
        .share_mode(if edit { 0 } else { FILE_SHARE_READ })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| INVALID)?;
    if identity(&file)? != stamp.file {
        return Err(INVALID);
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(LINK_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() as u64 > LINK_LIMIT || <[u8; 32]>::from(Sha256::digest(&bytes)) != stamp.digest {
        return Err(INVALID);
    }
    Ok((file, bytes))
}

fn reserve(dir: &Path, title: &str) -> Result<(String, File)> {
    for n in 0..100 {
        let name = name(title, n);
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir.join(&name))
        {
            Ok(file) => return Ok((name, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(DISK),
        }
    }
    Err(DISK)
}

fn rewrite(file: &mut File, bytes: &[u8]) -> std::io::Result<()> {
    file.rewind()?;
    file.write_all(bytes)?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()
}

fn encode_icon(raw: &[u8]) -> Result<Vec<u8>> {
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    let mut reader = image::ImageReader::with_format(Cursor::new(raw), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| ICON)?;
    let mut frames = Vec::new();
    for edge in [16, 24, 32, 48, 64, 128, 256] {
        let resized = image
            .resize(edge, edge, image::imageops::FilterType::Lanczos3)
            .into_rgba8();
        let mut pixels = image::RgbaImage::new(edge, edge);
        image::imageops::replace(
            &mut pixels,
            &resized,
            i64::from((edge - resized.width()) / 2),
            i64::from((edge - resized.height()) / 2),
        );
        frames.push(
            IcoFrame::as_png(&pixels, edge, edge, image::ExtendedColorType::Rgba8)
                .map_err(|_| ICON)?,
        );
    }
    let mut out = Vec::new();
    IcoEncoder::new(&mut out)
        .encode_images(&frames)
        .map_err(|_| ICON)?;
    Ok(out)
}

fn icon(job: &Job, root: &Path, exe: &Path) -> Result<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    if let Some(path) = &job.icon {
        if !path.starts_with(root) || !path.parent().is_some_and(install::is_local_folder) {
            return Err(ICON);
        }
        let raw = read(path, 16 * 1024 * 1024).map_err(|_| ICON)?;
        let expected = crate::artwork::digest(&raw);
        if path.file_stem().and_then(|s| s.to_str()) != Some(expected.as_str()) {
            return Err(ICON);
        }
        let bytes = encode_icon(&raw)?;
        // A new name also invalidates Explorer's per-path icon cache.
        let key = crate::artwork::digest(&bytes);
        let path = root.join("ShortcutIcons").join(format!("{key}.ico"));
        install::write_metadata(&path, &bytes).map_err(|_| ICON)?;
        return Ok(path);
    }
    if let Target::File(path) = &job.binding.target {
        if path.parent().is_some_and(install::is_local_folder)
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            && fs::symlink_metadata(path).is_ok_and(|m| {
                m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            })
        {
            return Ok(path.clone());
        }
    }
    Ok(exe.to_owned())
}

pub(super) fn lookup(ticket: Ticket) -> Result<Binding> {
    let mut rows = receipts(&root()?)?
        .into_iter()
        .filter(|row| row.ticket == ticket);
    let row = rows.next().ok_or(INVALID)?;
    if ticket.0 == 0 || rows.next().is_some() || !valid_name(&row.name) {
        return Err(INVALID);
    }
    verified(&desktop()?.join(&row.name), &row.stamp, false)?;
    Ok(row.binding)
}

fn write(job: Job) -> Result<&'static str> {
    let root = root()?;
    let mut rows = receipts(&root)?;
    let same_game =
        |r: &Receipt| r.binding.profile == job.binding.profile && r.binding.uid == job.binding.uid;
    let previous = rows.iter().find(|r| same_game(r) && valid_name(&r.name));
    if !job.create && previous.is_none_or(|r| r.binding != job.binding) {
        return Err(INVALID);
    }
    let apartment = shell::Apartment::open()?;
    let dir = desktop()?;
    let old = previous.and_then(|r| {
        let (file, bytes) = verified(&dir.join(&r.name), &r.stamp, true).ok()?;
        Some((r.name.clone(), file, bytes))
    });
    let ticket = next_ticket(&job, previous, old.is_some())?;
    let exe = std::env::current_exe().map_err(|_| DISK)?;
    if !exe.parent().is_some_and(install::is_local_folder) {
        return Err(DISK);
    }
    let icon = icon(&job, &root, &exe)?;
    let bytes = apartment.generate(&root, &exe, ticket, &icon)?;
    if bytes.is_empty() || bytes.len() as u64 > LINK_LIMIT {
        return Err(DISK);
    }
    let (name, mut file, backup) = match old {
        Some((name, file, bytes)) => (name, file, Some(bytes)),
        None => {
            let (name, file) = reserve(&dir, &job.title)?;
            (name, file, None)
        }
    };
    let path = dir.join(&name);
    rows.retain(|row| !same_game(row));
    let commit = (|| {
        let stamp = Stamp {
            file: identity(&file)?,
            digest: Sha256::digest(&bytes).into(),
        };
        rows.push(Receipt {
            ticket,
            binding: job.binding,
            name,
            stamp,
        });
        let metadata = serde_json::to_vec(&rows).map_err(|_| DISK)?;
        if metadata.len() as u64 > INDEX_LIMIT {
            return Err(DISK);
        }
        rewrite(&mut file, &bytes).map_err(|_| DISK)?;
        install::write_metadata(&root.join(INDEX), &metadata).map_err(|_| DISK)
    })();
    if let Err(message) = commit {
        if let Some(old) = &backup {
            let _ = rewrite(&mut file, old);
        } else {
            let _ = install::discard_open(&file);
        }
        return Err(message);
    }
    drop(file);
    shell::notify(&path, backup.is_none());
    Ok(if backup.is_none() {
        super::CREATED
    } else {
        super::UPDATED
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refreshing_an_icon_never_creates_a_link_or_authorizes_another_owner() {
        let binding = Binding {
            profile: 1,
            uid: "test".into(),
            target: Target::Steam(42),
            owner: Some("first".into()),
        };
        let receipt = Receipt {
            ticket: Ticket(u128::MAX),
            binding: binding.clone(),
            name: name("Test", 0),
            stamp: Stamp {
                file: [1, 0, 5],
                digest: [0; 32],
            },
        };
        let receipt: Receipt =
            serde_json::from_slice(&serde_json::to_vec(&receipt).unwrap()).unwrap();
        let mut job = Job {
            binding,
            title: "Test".into(),
            icon: None,
            create: false,
        };
        assert!(next_ticket(&job, None, false).is_err());
        assert!(next_ticket(&job, Some(&receipt), false).is_err());
        assert!(next_ticket(&job, Some(&receipt), true).unwrap() == Ticket(u128::MAX));
        job.binding.owner = Some("second".into());
        assert!(next_ticket(&job, Some(&receipt), true).is_err());
    }

    #[test]
    fn desktop_names_are_confined_and_never_target_the_launchers_own_link() {
        for title in ["DASH", "CON.txt", "..", "..\\out", "a/b:c", "Тест", "💡"] {
            let first = name(title, 0);
            assert!(valid_name(&first));
            assert_ne!(first, "DASH.lnk");
            assert_ne!(first, name(title, 1));
        }
        for invalid in [
            "DASH.lnk",
            "..\\Game (DASH).lnk",
            "C:Game (DASH).lnk",
            "//host/F (DASH).lnk",
        ] {
            assert!(!valid_name(invalid));
        }
    }

    #[test]
    fn edits_replacements_and_hardlinks_are_not_owned_even_at_the_same_name() {
        // Plain bytes under a temporary directory, never Shell links or the real Desktop.
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test.bin");
        let other = temp.path().join("other.bin");
        let original = b"fixture A";
        fs::write(&path, original).unwrap();
        let stamp = Stamp {
            file: identity(&File::open(&path).unwrap()).unwrap(),
            digest: Sha256::digest(original).into(),
        };
        assert!(verified(&path, &stamp, true).is_ok());
        fs::write(&path, b"fixture B").unwrap();
        assert!(verified(&path, &stamp, true).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"fixture B");
        fs::write(&path, original).unwrap();
        fs::hard_link(&path, &other).unwrap();
        assert!(verified(&path, &stamp, true).is_err());
        fs::remove_file(&other).unwrap();
        fs::rename(&path, &other).unwrap();
        fs::write(&path, original).unwrap();
        assert!(verified(&path, &stamp, false).is_err());
    }

    #[test]
    fn icon_contains_windows_sizes_and_preserves_non_square_transparency() {
        let mut png = Cursor::new(Vec::new());
        let image = image::RgbaImage::from_pixel(40, 20, image::Rgba([32, 127, 99, 255]));
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let ico = encode_icon(png.get_ref()).unwrap();
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 7, 0]);
        let decoded = image::load_from_memory_with_format(&ico, image::ImageFormat::Ico)
            .unwrap()
            .into_rgba8();
        assert_eq!(decoded.dimensions(), (256, 256));
        assert_eq!(decoded.get_pixel(0, 0)[3], 0);
        assert_eq!(decoded.get_pixel(128, 128)[3], 255);
        assert!(encode_icon(b"not an image").is_err());
    }
}
