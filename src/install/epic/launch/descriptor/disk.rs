//! Only the exact BuildPatch bytes go to disk. Never persist an API response,
//! signed CDN request, parsed launch command, account ID or exchange code here.
//! Disk reads must still pass checked_selected_manifest against a NEW grant.
use super::{partial_file, Duration, MAX_MANIFEST};
use crate::install::{file_info, storage, transaction};
use std::{
    fs,
    io::ErrorKind,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

const TTL: Duration = Duration::from_secs(3 * 24 * 3600);
const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_FILES: usize = 32;
const EXT: &str = ".buildpatch";

pub(super) fn root() -> Option<PathBuf> {
    (!cfg!(any(test, feature = "previews")))
        .then(|| crate::library::data_path().join("epic-builds-v1"))
}

fn valid_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_size(size: u64) -> bool {
    (1..=MAX_MANIFEST as u64).contains(&size)
}

fn fresh(modified: SystemTime) -> bool {
    modified.elapsed().is_ok_and(|age| age < TTL)
}

pub(super) fn lookup(root: &Path, key: &str) -> Option<PathBuf> {
    storage::check_root(root).ok()?;
    if !valid_key(key) {
        return None;
    }
    let path = root.join(format!("{key}{EXT}"));
    let meta = partial_file(&path, false).ok()??.metadata().ok()?;
    // Only the writer evicts. The path could refer to a new file by now.
    (fresh(meta.modified().ok()?) && valid_size(meta.len())).then_some(path)
}

// Keep the checked handle until eviction. If a reader denies deletion or
// the path points at a link, reserve its footprint without modifying it.
fn candidate(path: &Path) -> std::io::Result<Option<(SystemTime, fs::File, u64)>> {
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_READ,
    };
    let file = fs::OpenOptions::new()
        .read(true)
        .access_mode(FILE_GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if file_info(&file)?.nNumberOfLinks != 1 || meta.permissions().readonly() {
        return Ok(None);
    }
    Ok(Some((meta.modified()?, file, meta.len())))
}

// Bound both directory work and retained bytes. Foreign files, links and
// reparse points are never eviction candidates. A failure only skips caching.
pub(super) fn put(root: &Path, key: &str, data: &[u8]) -> Option<()> {
    if !valid_key(key) || !valid_size(data.len() as u64) {
        return None;
    }
    storage::check_root(root).ok()?;
    fs::create_dir_all(root).ok()?;
    let name = format!("{key}{EXT}");
    let destination = root.join(&name);
    // NTFS can resolve a non-canonical spelling independent of read_dir.
    let existing = partial_file(&destination, false).ok()?.is_some();
    let mut replace = false;
    let mut space = MAX_BYTES - data.len() as u64;
    let mut slots = MAX_FILES - 1;
    let mut entries = Vec::new();
    for (n, entry) in fs::read_dir(root).ok()?.enumerate() {
        if n >= MAX_FILES * 4 {
            return None;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        let filename = entry.file_name();
        let Some(filename) = filename.to_str() else {
            continue;
        };
        let normalized = filename.to_ascii_lowercase();
        if !normalized.strip_suffix(EXT).is_some_and(valid_key) {
            continue;
        }
        if normalized == name {
            if !existing || filename != name {
                return None;
            }
            replace = true;
            continue;
        }
        if filename == normalized {
            match candidate(&entry.path()) {
                Ok(Some(item)) => {
                    entries.push(item);
                    continue;
                }
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                _ => {}
            }
        }
        // Windows provides this from the directory, even for locked files.
        let size = match entry.metadata() {
            Ok(m) => m.len(),
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        space = space.checked_sub(size)?;
        slots = slots.checked_sub(1)?;
    }
    if existing != replace {
        return None;
    }
    entries.sort_unstable_by_key(|row| std::cmp::Reverse(row.0));
    for (time, file, size) in entries {
        if fresh(time) && slots > 0 && size <= space && valid_size(size) {
            space -= size;
            slots -= 1;
        } else {
            transaction::discard_open(&file).ok()?;
        }
    }
    if partial_file(&destination, false).ok()?.is_some() != replace {
        return None;
    }
    transaction::write(&destination, data, replace).ok()
}

pub(super) fn save(root: PathBuf, key: &str, data: Vec<u8>) {
    if !valid_key(key) || !valid_size(data.len() as u64) {
        return;
    }
    // One writer, no unbounded queue of large manifests. Launch can proceed
    // without waiting on the filesystem or a fresh fsync.
    static WRITER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    if let (Ok(guard), Some(service)) = (WRITER.try_acquire(), crate::accounts::service()) {
        let key = key.to_owned();
        service.spawn_blocking(move || {
            let _guard = guard;
            let _ = put(&root, &key, &data);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_keys_and_size_limits() {
        assert!(valid_key(&"0123456789abcdef".repeat(4)));
        for invalid in [
            "a".repeat(63),
            "a".repeat(65),
            "A".repeat(64),
            "g".repeat(64),
            "é".repeat(32),
        ] {
            assert!(!valid_key(&invalid));
        }
        assert!(!valid_size(0));
        assert!(valid_size(1));
        assert!(valid_size(MAX_MANIFEST as u64));
        assert!(!valid_size(MAX_MANIFEST as u64 + 1));
        assert!(!valid_size(u64::MAX));
    }

    #[test]
    fn shared_and_locked_entries_consume_slots_without_blocking_other_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cache");
        fs::create_dir(&root).unwrap();
        let foreign = tmp.path().join("foreign");
        fs::write(&foreign, b"preserve").unwrap();
        let shared = root.join(format!("{}{EXT}", "a".repeat(64)));
        let uppercase = root.join(format!("{}.BUILDPATCH", "B".repeat(64)));
        fs::hard_link(&foreign, &shared).unwrap();
        fs::hard_link(&foreign, &uppercase).unwrap();
        let locked = root.join(format!("{}{EXT}", "c".repeat(64)));
        fs::write(&locked, b"locked").unwrap();
        let guard = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();
        for key in ["a", "b", "c"] {
            assert!(put(&root, &key.repeat(64), b"new").is_none());
        }
        for i in 0..MAX_FILES - 3 {
            fs::write(root.join(format!("{i:064x}{EXT}")), b"small").unwrap();
        }
        let key = "d".repeat(64);
        put(&root, &key, b"new").unwrap();
        drop(guard);
        assert_eq!(fs::read(lookup(&root, &key).unwrap()).unwrap(), b"new");
        assert_eq!(fs::read_dir(&root).unwrap().count(), MAX_FILES);
        assert_eq!(fs::read(locked).unwrap(), b"locked");
        for path in [foreign, shared, uppercase] {
            assert_eq!(fs::read(path).unwrap(), b"preserve");
        }
    }

    #[test]
    fn protected_entries_cannot_bypass_byte_quota() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let foreign = root.join("foreign");
        fs::File::create(&foreign)
            .unwrap()
            .set_len(MAX_BYTES)
            .unwrap();
        let link = root.join(format!("{}{EXT}", "a".repeat(64)));
        fs::hard_link(&foreign, &link).unwrap();
        assert!(put(root, &"b".repeat(64), b"x").is_none());
        assert_eq!(fs::metadata(link).unwrap().len(), MAX_BYTES);
    }
}
