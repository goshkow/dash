//! Read-only hints for Steam updates. Each directory is listed once. The
//! commit step independently enumerates the same paths and compares identities.
use super::{storage, FileId, FileTimes};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    mem::{offset_of, size_of, size_of_val},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::ERROR_NO_MORE_FILES,
    Storage::FileSystem::{
        FileIdBothDirectoryInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        GetFinalPathNameByHandleW, GetLongPathNameW, GetVolumeInformationByHandleW,
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO,
        FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
    },
};

enum Entry {
    Directory(FileId),
    File(FileId, FileTimes, u64),
}

type Directory = HashMap<OsString, Entry>;

#[derive(Default)]
pub(super) struct Snapshot {
    root: Option<PathBuf>,
    long_root: PathBuf,
    dirs: HashMap<PathBuf, Option<Directory>>,
}

impl Snapshot {
    pub(super) fn take(
        &mut self,
        root: &Path,
        rel: &Path,
        size: u64,
    ) -> Option<(FileId, FileTimes)> {
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        if self.root.as_deref() != Some(root) {
            storage::check_root(root).ok()?;
            let long = long_directory_name(root)?;
            if long != root {
                storage::check_root(&long).ok()?;
            }
            self.dirs.clear();
            self.root = Some(root.to_owned());
            self.long_root = long;
        }
        let root = self.long_root.as_path();
        let parent = rel.parent()?;
        if !self.dirs.contains_key(parent) {
            for path in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
                if self.dirs.contains_key(path) {
                    continue;
                }
                // Require the exact non-reparse child observed in the parent.
                // A failed listing, renamed directory or junction falls back.
                let expected = if let Some(ancestor) = path.parent() {
                    match self.dirs.get(ancestor)?.as_ref()?.get(path.file_name()?)? {
                        Entry::Directory(id) => Some(*id),
                        _ => return None,
                    }
                } else {
                    None
                };
                let entries = match expected {
                    Some(_) => list(&root.join(path), expected),
                    None => list(root, None),
                };
                self.dirs.insert(path.to_owned(), entries);
            }
        }
        match self.dirs.get(parent)?.as_ref()?.get(rel.file_name()?)? {
            Entry::File(id, times, len) if *len == size => Some((*id, *times)),
            _ => None,
        }
    }
}

// Windows can supply an 8.3 alias for a library or TEMP. Expand only the
// validated root once, without resolving junctions as canonicalize would.
// Relative names still have to match the parent listing exactly.
fn long_directory_name(path: &Path) -> Option<PathBuf> {
    let input: Vec<u16> = path.to_str()?.encode_utf16().chain([0]).collect();
    let mut expanded = [0u16; 1024];
    let n =
        unsafe { GetLongPathNameW(input.as_ptr(), expanded.as_mut_ptr(), expanded.len() as u32) }
            as usize;
    if n == 0 || n >= expanded.len() {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&expanded[..n])))
}

fn ntfs(file: &fs::File) -> bool {
    let mut name = [0u16; 32];
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    ok != 0 && name[..5].iter().copied().eq("NTFS\0".encode_utf16())
}

fn list(path: &Path, expected: Option<FileId>) -> Option<Directory> {
    let file = fs::OpenOptions::new()
        .read(true)
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let handle = file.as_raw_handle();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0
        || info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
            != FILE_ATTRIBUTE_DIRECTORY
    {
        return None;
    }
    let serial = info.dwVolumeSerialNumber;
    if let Some(id) = expected {
        if id != [serial, info.nFileIndexHigh, info.nFileIndexLow] {
            return None;
        }
    } else if !ntfs(&file) {
        return None;
    }
    // Validate the opened handle too, in case an ancestor was redirected
    // between the earlier checks and this open. Long names can fall back.
    let mut actual = [0u16; 1024];
    let n =
        unsafe { GetFinalPathNameByHandleW(handle, actual.as_mut_ptr(), actual.len() as u32, 0) }
            as usize;
    let actual = String::from_utf16(actual.get(..n)?).ok()?;
    let expected_path = path
        .to_str()?
        .trim_end_matches(['\\', '/'])
        .replace('/', "\\");
    if !actual
        .strip_prefix(r"\\?\")?
        .eq_ignore_ascii_case(&expected_path)
    {
        return None;
    }
    let mut entries = Directory::new();
    // Windows requires an eight-byte aligned chain of variable-length records.
    let mut buf = vec![0u64; 8192];
    loop {
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileIdBothDirectoryInfo,
                buf.as_mut_ptr().cast(),
                size_of_val(buf.as_slice()) as u32,
            )
        };
        if ok == 0 {
            return (std::io::Error::last_os_error().raw_os_error()
                == Some(ERROR_NO_MORE_FILES as i32))
            .then_some(entries);
        }
        append(&buf, serial, &mut entries)?;
        buf.fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::super::Locked;
    use super::*;

    #[test]
    fn snapshot_accepts_a_short_root_but_not_short_or_mismatched_asset_names() {
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Steam Library With Spaces");
        fs::create_dir(&root).unwrap();
        let rel = Path::new("Long Asset Name.bundle");
        fs::write(root.join(rel), b"DATA").unwrap();
        let locked = Locked::open(&root.join(rel), None, false).unwrap();
        if !ntfs(&locked.file) {
            return;
        }
        let short = |path: &Path| {
            let wide: Vec<u16> = path.to_str().unwrap().encode_utf16().chain([0]).collect();
            let mut out = [0u16; 1024];
            let len =
                unsafe { GetShortPathNameW(wide.as_ptr(), out.as_mut_ptr(), out.len() as u32) }
                    as usize;
            assert!(len > 0 && len < out.len());
            PathBuf::from(OsString::from_wide(&out[..len]))
        };
        // On volumes without 8.3 names Windows returns the original spelling.
        let alias = short(&root);
        let mut snapshot = Snapshot::default();
        assert_eq!(snapshot.take(&alias, rel, 4).unwrap().0, locked.id);
        let short_file = short(&root.join(rel));
        let name = Path::new(short_file.file_name().unwrap());
        if name != rel {
            assert!(snapshot.take(&alias, name, 4).is_none());
        }
        assert!(snapshot
            .take(&alias, Path::new("long asset name.bundle"), 4)
            .is_none());
    }

    #[test]
    fn steam_snapshot_matches_locked_ntfs_metadata_and_exact_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let rel = Path::new(r"Bundles\Данные\A.bundle");
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"DATA").unwrap();
        fs::write(root.join("Other.bundle"), b"ab").unwrap();
        let locked = Locked::open(&path, None, false).unwrap();
        if !ntfs(&locked.file) {
            return;
        }
        let mut snapshot = Snapshot::default();
        let (id, times) = snapshot.take(root, rel, 4).unwrap();
        assert_eq!(id, locked.id);
        assert!(Some(times) == FileTimes::read(&locked.file));
        assert_eq!(snapshot.dirs.len(), 3);
        assert!(snapshot.take(root, rel, 5).is_none());
        assert!(snapshot
            .take(root, Path::new(r"Bundles\Данные\a.bundle"), 4)
            .is_none());
        assert!(snapshot.take(root, Path::new("Bundles"), 0).is_none());
        assert!(snapshot
            .take(root, Path::new(r"..\Other.bundle"), 2)
            .is_none());
        assert!(snapshot.take(root, Path::new("Other.bundle"), 2).is_some());
        let other = tempfile::tempdir().unwrap();
        assert!(snapshot.take(other.path(), rel, 4).is_none());
    }

    #[test]
    fn steam_snapshot_bounds_records_and_ignores_reparse_points() {
        let mut words = [0u64; 16];
        let mut entries = Directory::new();
        assert!(append(&words[..1], 1, &mut entries).is_none());
        for (next, bytes) in [
            (0, 0),
            (0, 3),
            (0, 26),
            (112, 16),
            (113, 2),
            (128, 2),
            (256, 2),
        ] {
            let item = unsafe { &mut *words.as_mut_ptr().cast::<FILE_ID_BOTH_DIR_INFO>() };
            item.NextEntryOffset = next;
            item.FileNameLength = bytes;
            assert!(append(&words, 1, &mut entries).is_none());
        }
        let item = unsafe { &mut *words.as_mut_ptr().cast::<FILE_ID_BOTH_DIR_INFO>() };
        item.NextEntryOffset = 0;
        item.FileNameLength = 2;
        item.FileName[0] = b'a' as u16;
        item.FileId = 42;
        item.CreationTime = 1;
        item.LastWriteTime = 2;
        item.ChangeTime = 3;
        item.FileAttributes = FILE_ATTRIBUTE_REPARSE_POINT;
        append(&words, 1, &mut entries).unwrap();
        assert!(entries.is_empty());
    }
}

fn append(mut words: &[u64], serial: u32, entries: &mut Directory) -> Option<()> {
    const NAME: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
    loop {
        let available = size_of_val(words);
        if available < size_of::<FILE_ID_BOTH_DIR_INFO>() {
            return None;
        }
        // The aligned, initialized slice contains a full fixed header. All
        // fields are integers. Check the trailing UTF-16 separately below.
        let item = unsafe { &*words.as_ptr().cast::<FILE_ID_BOTH_DIR_INFO>() };
        let bytes = item.FileNameLength as usize;
        let next = item.NextEntryOffset as usize;
        if bytes == 0
            || bytes > 255 * 2
            || bytes % 2 != 0
            || NAME + bytes > available
            || (next != 0 && (next % 8 != 0 || next < NAME + bytes || next > available))
        {
            return None;
        }
        if item.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 && item.FileId != 0 {
            let name = unsafe {
                std::slice::from_raw_parts(
                    words.as_ptr().cast::<u8>().add(NAME).cast::<u16>(),
                    bytes / 2,
                )
            };
            let name = OsString::from_wide(name);
            let index = item.FileId as u64;
            let id = [serial, (index >> 32) as u32, index as u32];
            let times = FileTimes([item.CreationTime, item.LastWriteTime, item.ChangeTime]);
            let entry = if item.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                Some(Entry::Directory(id))
            } else if item.EndOfFile >= 0 && times.0.iter().all(|&t| t > 0) {
                Some(Entry::File(id, times, item.EndOfFile as u64))
            } else {
                None
            };
            if let Some(entry) = entry {
                if entries.len() >= 262_144 || entries.insert(name, entry).is_some() {
                    return None;
                }
            }
        }
        if next == 0 {
            return Some(());
        }
        words = words.get(next / 8..)?;
    }
}
