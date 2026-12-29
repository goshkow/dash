//! Restore only the existing file chosen in the picker. Cloud names are
//! compared as labels and never joined to a directory on disk.
use super::{archive::lock_folder, MAX_COPY_SIZE, SAVE_ERROR};
use crate::install::{discard_open, file_info, relative, rename_open};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "Выберите локальный файл сохранения с тем же именем";
const UNAVAILABLE: &str = "Файл недоступен. Закройте игру и проверьте доступ к сохранению";
const CHANGED: &str = "Файл изменился. Сравните сохранения ещё раз";
const RECOVERY: &str =
    "Не удалось вернуть файл на место. Исходное сохранение лежит рядом в копии DASH-*.bak";

fn safe_component(name: &str) -> bool {
    let folded = name.to_lowercase();
    !matches!(name, "" | "." | "..")
        && !folded.starts_with("startu~")
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && !matches!(
            folded.as_str(),
            "startup" | "автозагрузка" | "config" | "system32" | "syswow64"
        )
        && !matches!(
            folded.split('.').next().unwrap_or("").trim_end(),
            "com¹" | "com²" | "com³" | "lpt¹" | "lpt²" | "lpt³"
        )
}

fn save_leaf(remote: &str) -> Option<&str> {
    if remote.len() > 4096 || !remote.split(['/', '\\']).all(safe_component) {
        return None;
    }
    // Apply the installer's lexical Windows device and stream checks.
    relative(remote).ok()?;
    let leaf = remote.rsplit(['/', '\\']).next()?;
    let (stem, extension) = leaf.rsplit_once('.')?;
    let normalized = stem.to_ascii_lowercase();
    if stem.trim().is_empty()
        || leaf.encode_utf16().count() > 255
        || stem.contains('~')
        || ["settings", "config", "preferences", "options"]
            .iter()
            .any(|word| normalized.contains(*word))
        || normalized.split('.').any(|part| {
            matches!(
                part,
                "ntuser"
                    | "usrclass"
                    | "autorun"
                    | "startup"
                    | "exe"
                    | "dll"
                    | "cmd"
                    | "bat"
                    | "ps1"
            )
        })
    {
        return None;
    }
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "sav" | "save" | "dat" | "sl2" | "ess" | "skse" | "slot" | "sfs" | "lsv"
    )
    .then_some(leaf)
}

pub(super) fn eligible(remote_name: &str) -> bool {
    save_leaf(remote_name).is_some()
}

fn fingerprint(mut reader: impl Read, mut bytes: u64) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut buf = vec![0; 64 * 1024];
    while bytes > 0 {
        let n = bytes.min(buf.len() as u64) as usize;
        reader.read_exact(&mut buf[..n]).map_err(|_| CHANGED)?;
        hash.update(&buf[..n]);
        bytes -= n as u64;
    }
    if reader.read(&mut buf[..1]).map_err(|_| CHANGED)? != 0 {
        return Err(CHANGED);
    }
    Ok(hash.finalize().into())
}

#[derive(PartialEq, Eq)]
struct Snapshot {
    path: PathBuf,
    id: [u32; 3],
    created: u64,
    modified: Option<SystemTime>,
    bytes: u64,
    hash: [u8; 32],
}

// Keep the directory guards and this handle alive throughout publication.
fn open_local(path: &Path) -> Result<(File, Snapshot)> {
    let file = OpenOptions::new()
        .access_mode(FILE_GENERIC_READ | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| UNAVAILABLE)?;
    let info = file_info(&file).map_err(|_| INVALID)?;
    let meta = file.metadata().map_err(|_| UNAVAILABLE)?;
    if meta.len() > MAX_COPY_SIZE {
        return Err("Для восстановления нужен локальный файл до 128 МиБ");
    }
    if info.nNumberOfLinks != 1
        || info.dwFileAttributes
            & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_SYSTEM)
            != 0
    {
        return Err("Выберите обычный файл без жёстких ссылок и защиты от записи");
    }
    let snapshot = Snapshot {
        path: path.to_owned(),
        id: [
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ],
        created: meta.creation_time(),
        modified: meta.modified().ok(),
        bytes: meta.len(),
        hash: fingerprint(&file, meta.len())?,
    };
    Ok((file, snapshot))
}

pub(super) struct Candidate {
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: Option<u64>,
    pub identical: bool,
    local: Snapshot,
    cloud: [u8; 32],
}

pub(super) fn inspect(path: PathBuf, remote_name: &str, data: &[u8]) -> Result<Candidate> {
    let leaf = save_leaf(remote_name).ok_or(INVALID)?;
    let selected = path.file_name().and_then(|v| v.to_str()).ok_or(INVALID)?;
    let folder = path.parent().ok_or(INVALID)?;
    if !selected.eq_ignore_ascii_case(leaf)
        || !folder
            .iter()
            .all(|v| v.to_str().is_some_and(safe_component))
    {
        return Err(INVALID);
    }
    if data.is_empty() || data.len() as u64 > MAX_COPY_SIZE {
        return Err("Для восстановления нужен непустой облачный файл до 128 МиБ");
    }
    let cloud = Sha256::digest(data).into();
    let _guards = lock_folder(folder)?;
    let (_, local) = open_local(&path)?;
    Ok(Candidate {
        path,
        bytes: local.bytes,
        modified: local
            .modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs()),
        identical: local.hash == cloud,
        local,
        cloud,
    })
}

// The original is now at its final backup name. A racing writer may have
// occupied the vacated path. Never replace that writer's file, even on undo.
fn publish(original: &File, staged: &File, path: &Path) -> Result<()> {
    if rename_open(staged, path).is_err() {
        rename_open(original, path).map_err(|_| RECOVERY)?;
        return Err("Не удалось заменить сохранение. Исходный файл возвращён на место");
    }
    Ok(())
}

fn backup_name(path: &Path) -> Result<String> {
    let leaf = path.file_name().and_then(|v| v.to_str()).ok_or(INVALID)?;
    let stamp = crate::library::now();
    for n in 1..=999 {
        let mut name = format!("DASH-{stamp}-{n}-{leaf}.bak");
        if name.encode_utf16().count() > 255 {
            name = format!("DASH-{stamp}-{n}.bak");
        }
        match path.with_file_name(&name).symlink_metadata() {
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(name),
            Err(_) => return Err(SAVE_ERROR),
        }
    }
    Err(SAVE_ERROR)
}

pub(super) struct Prepared {
    path: PathBuf,
    backup: String,
    original: File,
    staged: File,
    published: bool,
    _guards: Vec<File>,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.published {
            let _ = discard_open(&self.staged);
        }
    }
}

impl Prepared {
    // Called only after the UI rechecks the account, game and selection.
    // Neither rename can replace a competing file.
    pub(super) fn commit(mut self) -> Result<String> {
        rename_open(&self.original, &self.path.with_file_name(&self.backup))
            .map_err(|_| SAVE_ERROR)?;
        publish(&self.original, &self.staged, &self.path)?;
        self.published = true;
        Ok(std::mem::take(&mut self.backup))
    }
}

impl Candidate {
    pub(super) fn prepare(self, data: &[u8]) -> Result<Prepared> {
        if self.path.as_os_str() != self.local.path.as_os_str()
            || data.len() as u64 > MAX_COPY_SIZE
            || <[u8; 32]>::from(Sha256::digest(data)) != self.cloud
        {
            return Err(CHANGED);
        }
        if self.cloud == self.local.hash {
            return Err("Сохранения уже совпадают");
        }
        let folder = self.path.parent().ok_or(INVALID)?;
        let guards = lock_folder(folder)?;
        let (original, current) = open_local(&self.path)?;
        if current != self.local {
            return Err(CHANGED);
        }
        let backup = backup_name(&self.path)?;
        // Path-based tempfile cleanup could unlink an unrelated replacement.
        let staged = tempfile::Builder::new()
            .prefix(".dash-restore-")
            .rand_bytes(16)
            .disable_cleanup(true)
            .make_in(folder, |path| {
                OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
                    .share_mode(0)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(path)
            })
            .map_err(|_| SAVE_ERROR)?
            .into_file();
        let mut prepared = Prepared {
            path: self.path,
            backup,
            original,
            staged,
            published: false,
            _guards: guards,
        };
        prepared.staged.write_all(data).map_err(|_| SAVE_ERROR)?;
        prepared.staged.sync_all().map_err(|_| SAVE_ERROR)?;
        prepared.staged.rewind().map_err(|_| SAVE_ERROR)?;
        if fingerprint(&prepared.staged, data.len() as u64)? != self.cloud {
            return Err(SAVE_ERROR);
        }
        Ok(prepared)
    }

    #[cfg(test)]
    pub(super) fn restore(self, data: &[u8]) -> Result<String> {
        self.prepare(data)?.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slot.sav");
        fs::write(&path, b"old").unwrap();
        (dir, path)
    }

    fn preview(path: &Path) -> Candidate {
        inspect(path.to_owned(), r"game\slot.SAV", b"cloud").unwrap()
    }

    #[test]
    fn only_plain_save_labels_and_matching_local_names_are_allowed() {
        for label in [
            "game/slot.save",
            "slot.dat",
            "файл.ess",
            "slot.SL2",
            "a.skse",
            "account/1.slot",
            "a.sfs",
            "slot.lsv",
        ] {
            assert!(eligible(label), "{label}");
        }
        for label in [
            "",
            ".sav",
            "../slot.sav",
            r"C:\slot.sav",
            r"\\server\slot.sav",
            "slot.sav.exe",
            "game.cmd.sav",
            "task.lnk",
            "ntuser.dat",
            "config.dat",
            "GameUserSettings.dat",
            "COM¹.sav",
            "Startup/a.sav",
            "slot.sav:stream.sav",
            "CON.sav",
            "slot\u{202e}.sav",
        ] {
            assert!(!eligible(label), "{label}");
        }
        let (dir, path) = fixture();
        assert!(inspect(path.clone(), "other.sav", b"new").is_err());
        assert!(inspect(path, "slot.sav", b"").is_err());
        assert!(inspect(dir.path().join("a.sav"), "a.sav", b"new").is_err());
        let startup = dir.path().join("StartUp");
        fs::create_dir(&startup).unwrap();
        fs::write(startup.join("slot.sav"), b"keep").unwrap();
        assert!(inspect(startup.join("slot.sav"), "slot.sav", b"new").is_err());
    }

    #[test]
    fn cancelled_preparation_unlocks_the_original_and_removes_only_the_staged_file() {
        fn assert_send<T: Send>() {}
        assert_send::<Prepared>();
        let (dir, path) = fixture();
        let pending = preview(&path).prepare(b"cloud").unwrap();
        let staged = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|p| p != &path)
            .unwrap();
        assert!(!dir.path().join(&pending.backup).exists());
        assert!(fs::write(&path, b"changed").is_err());
        assert!(fs::write(&staged, b"changed").is_err());
        drop(pending);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert!(!staged.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn backup_name_taken_after_preparation_aborts_before_moving_the_original() {
        let (dir, path) = fixture();
        let pending = preview(&path).prepare(b"cloud").unwrap();
        let occupied = dir.path().join(&pending.backup);
        fs::write(&occupied, b"keep").unwrap();
        assert!(pending.commit().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read(&occupied).unwrap(), b"keep");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn restoring_twice_keeps_both_originals_and_does_not_repeat_identical_writes() {
        let (dir, path) = fixture();
        let first = preview(&path);
        assert_eq!(first.bytes, 3);
        assert!(first.modified.is_some() && !first.identical);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        let backup = first.restore(b"cloud").unwrap();
        assert!(backup.starts_with("DASH-") && backup.ends_with("-slot.sav.bak"));
        assert_eq!(fs::read(&path).unwrap(), b"cloud");
        let same = preview(&path);
        assert!(same.identical && same.restore(b"cloud").is_err());
        let next = inspect(path.clone(), "slot.sav", b"other").unwrap();
        let second = next.restore(b"other").unwrap();
        assert_ne!(backup, second);
        assert_eq!(fs::read(&path).unwrap(), b"other");
        assert_eq!(fs::read(dir.path().join(backup)).unwrap(), b"old");
        assert_eq!(fs::read(dir.path().join(second)).unwrap(), b"cloud");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn changed_bytes_replaced_identity_and_busy_files_fail_before_writing() {
        let (dir, path) = fixture();
        assert!(preview(&path).restore(b"other").is_err());
        let pending = preview(&path);
        fs::write(&path, b"new").unwrap();
        assert!(pending.restore(b"cloud").is_err());
        let pending = preview(&path);
        fs::rename(&path, dir.path().join("moved")).unwrap();
        fs::write(&path, b"new").unwrap();
        assert!(pending.restore(b"cloud").is_err());
        let pending = preview(&path);
        let reader = File::open(&path).unwrap();
        assert!(pending.restore(b"cloud").is_err());
        drop(reader);
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        assert!(fingerprint(b"ab".as_slice(), 3).is_err());
        assert!(fingerprint(b"abcd".as_slice(), 3).is_err());
    }

    #[test]
    fn hard_links_created_during_comparison_are_rejected() {
        let (dir, path) = fixture();
        let pending = preview(&path);
        fs::hard_link(&path, dir.path().join("linked")).unwrap();
        assert!(pending.restore(b"cloud").is_err());
        assert!(inspect(path.clone(), "slot.sav", b"new").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
    }

    #[test]
    fn failed_publication_rolls_back_without_overwriting_a_competing_file() {
        let (dir, path) = fixture();
        let backup = dir.path().join("DASH-test.bak");
        let incoming = dir.path().join("staged");
        fs::write(&incoming, b"cloud").unwrap();
        let (old, _) = open_local(&path).unwrap();
        rename_open(&old, &backup).unwrap();
        // A read-only handle lacks DELETE, forcing publication to fail.
        assert!(publish(&old, &File::open(&incoming).unwrap(), &path).is_err());
        drop(old);
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert!(!backup.exists());

        let (old, _) = open_local(&path).unwrap();
        let (new, _) = open_local(&incoming).unwrap();
        rename_open(&old, &backup).unwrap();
        fs::write(&path, b"winner").unwrap();
        assert_eq!(publish(&old, &new, &path), Err(RECOVERY));
        drop((old, new));
        assert_eq!(fs::read(&path).unwrap(), b"winner");
        assert_eq!(fs::read(&backup).unwrap(), b"old");
        assert_eq!(fs::read(&incoming).unwrap(), b"cloud");
    }
}
