//! Permission to maintain one DASH installation. Steam's own manifest,
//! .installed list and saved login are never evidence of this permission.
use super::*;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
};

pub(super) const OWNER: &str = "dash-steam-root.v1";
const FOREIGN: &str =
    "В папке встроенного Steam найдены файлы другой установки. DASH не будет их менять.";

fn absent(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

// Keep the directory open without delete sharing across setup. In particular
// an updater cannot exchange package for a junction while files are staged.
fn directory(dir: &Path) -> Result<(File, String), &'static str> {
    if !crate::install::is_local_folder(dir) {
        return Err(DISK_FAILED);
    }
    let handle = File::options()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)
        .map_err(|_| DISK_FAILED)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | REPARSE_POINT)
            != FILE_ATTRIBUTE_DIRECTORY
        || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
    {
        return Err(DISK_FAILED);
    }
    let identity = format!(
        "{:08x}-{:08x}{:08x}-{:08x}{:08x}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime,
    );
    Ok((handle, identity))
}

fn single_file(path: &Path) -> bool {
    File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .and_then(|f| crate::install::file_info(&f))
        .is_ok_and(|info| info.nNumberOfLinks == 1)
}

fn pending_flag(path: &Path) -> bool {
    single_file(path) && read_metadata(path, 1).as_deref() == Some("1")
}

fn evidence(dir: &Path, identity: &str) -> bool {
    let owner = dir.join(OWNER);
    let bound = !absent(&owner);
    if bound {
        // A copied or damaged binding never falls back to legacy evidence.
        if !single_file(&owner) || read_metadata(&owner, 64).as_deref() != Some(identity) {
            return false;
        }
        // A directory can be reused in place. Require our publication
        // records, or evidence that our last publication was interrupted.
        if pending_flag(&dir.join(PENDING)) {
            return true;
        }
    }
    let receipt = dir.join(RECEIPT);
    let index_only = bound && absent(&receipt);
    if !index_only && !single_file(&receipt) {
        return false;
    }
    if let Some(raw) = read_metadata(&dir.join(MANIFEST), MAX_MANIFEST_BYTES as u64) {
        if parse_manifest(&raw).is_ok()
            && read_inventory(&receipt, Some(&raw), Inventory::Core).is_some_and(|entries| {
                CORE_IMAGES.iter().all(|name| {
                    entries
                        .iter()
                        .any(|e| e.size > 0 && e.rel_path.eq_ignore_ascii_case(name))
                })
            })
        {
            return true;
        }
    }
    // Valve's updater can replace the manifest while leaving both private
    // DASH records intact. Require agreement on their original publication.
    #[cfg(any(test, not(feature = "previews")))]
    if single_file(&dir.join(INDEX)) && wire::publication_index(dir, index_only) {
        return true;
    }
    false
}

pub(super) fn owned(root: &Path) -> bool {
    let Ok((_handle, identity)) = directory(root) else {
        return false;
    };
    let dir = root.join("package");
    crate::install::is_local_folder(&dir) && evidence(&dir, &identity)
}

#[cfg(any(test, not(feature = "previews")))]
fn only_packages(root: &Path) -> Result<(), &'static str> {
    for entry in fs::read_dir(root).map_err(|_| DISK_FAILED)? {
        if !entry
            .map_err(|_| DISK_FAILED)?
            .file_name()
            .eq_ignore_ascii_case("package")
        {
            return Err(FOREIGN);
        }
    }
    Ok(())
}

#[cfg(any(test, not(feature = "previews")))]
fn pending_temporary(name: &str) -> bool {
    // Exact lowercase, unpadded PID and Unix nanoseconds from transaction::nonce.
    let Some((pid, nanos)) = name
        .strip_suffix(".writing")
        .and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    let (Ok(pid), Ok(nanos)) = (
        u32::from_str_radix(pid, 16),
        u128::from_str_radix(nanos, 16),
    ) else {
        return false;
    };
    pid != 0 && name == format!("{pid:x}-{nanos:x}.writing")
}

#[cfg(any(test, not(feature = "previews")))]
pub(super) fn mark_pending(path: &Path) -> Result<(), &'static str> {
    if pending_flag(path) {
        return Ok(());
    }
    if !absent(path) {
        return Err(FOREIGN);
    }
    crate::install::write_metadata(path, b"1").map_err(|_| DISK_FAILED)
}

#[cfg(any(test, not(feature = "previews")))]
fn cache_only(dir: &Path) -> Result<(), &'static str> {
    let interrupted = pending_flag(&dir.join(PENDING));
    let mut writing = false;
    for entry in fs::read_dir(dir).map_err(|_| DISK_FAILED)? {
        let entry = entry.map_err(|_| DISK_FAILED)?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_str().ok_or(FOREIGN)?;
        // A crash during extraction may strand tempfile's staging directory
        // or a temporary archive. Do not descend into or reuse either one.
        if interrupted
            && name.strip_prefix(".tmp").is_some_and(|suffix| {
                suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
            })
            && (crate::install::is_local_folder(&path) || single_file(&path))
        {
            continue;
        }
        if !single_file(&path) {
            return Err(DISK_FAILED);
        }
        // A crash can precede the very first pending rename. Never delete
        // or consume this file, and never treat it as ownership evidence.
        if !writing
            && pending_temporary(name)
            && matches!(read_metadata(&path, 1).as_deref(), Some("" | "1"))
        {
            writing = true;
            continue;
        }
        if !wire::archive_name(name) && !(name == PENDING && interrupted) {
            return Err(FOREIGN);
        }
    }
    Ok(())
}

#[cfg(any(test, not(feature = "previews")))]
pub(super) fn check_destination(root: &Path) -> Result<(), &'static str> {
    if !root.parent().is_some_and(crate::install::is_local_folder) {
        return Err(DISK_FAILED);
    }
    if absent(root) || owned(root) {
        return Ok(());
    }
    let _root = directory(root)?;
    only_packages(root)?;
    let dir = root.join("package");
    if !absent(&dir) {
        let _package = directory(&dir)?;
        cache_only(&dir)?;
    }
    Ok(())
}

#[cfg(any(test, not(feature = "previews")))]
pub(super) fn legacy_layout(root: &Path) -> bool {
    let dir = root.join("package");
    [OWNER, RECEIPT, INDEX].iter().all(|n| absent(&dir.join(n)))
        && (absent(&dir.join(PENDING)) || pending_flag(&dir.join(PENDING)))
        && [INSTALLED, MANIFEST]
            .iter()
            .all(|n| single_file(&dir.join(n)))
        && CORE_IMAGES.iter().all(|n| single_file(&root.join(n)))
        && [
            "config",
            "userdata",
            "steamapps",
            "logs",
            "appcache",
            "dumps",
        ]
        .iter()
        .all(|n| absent(&root.join(n)) || crate::install::is_local_folder(&root.join(n)))
}

#[test]
fn runtime_ownership_rejects_shared_targets_during_update_and_recovery() {
    for recovering in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let mut initial = Setup::begin(&root).unwrap();
        mark_pending(&root.join("package").join(PENDING)).unwrap();
        initial.before_publication().unwrap();
        drop(initial);
        let setup = if recovering {
            Setup::recover(&root, |_| true).unwrap()
        } else {
            Setup::begin(&root).unwrap()
        };
        let source = temp.path().join("staged");
        let live = temp.path().join("outside");
        let dest = root.join("steam.exe");
        fs::write(&source, b"new").unwrap();
        fs::write(&live, b"old").unwrap();
        fs::hard_link(&live, &dest).unwrap();
        let mut permissions = fs::metadata(&live).unwrap().permissions();
        for readonly in [false, true] {
            permissions.set_readonly(readonly);
            fs::set_permissions(&live, permissions.clone()).unwrap();
            assert_eq!(setup.publish_file(&source, &dest), Err(FOREIGN));
            assert_eq!(
                fs::metadata(&live).unwrap().permissions().readonly(),
                readonly
            );
            assert_eq!(fs::read(&source).unwrap(), b"new");
            assert_eq!(fs::read(&dest).unwrap(), b"old");
        }
        permissions.set_readonly(false);
        fs::set_permissions(&live, permissions.clone()).unwrap();
        fs::remove_file(&dest).unwrap();
        fs::write(&dest, b"replaceable").unwrap();
        permissions.set_readonly(true);
        fs::set_permissions(&dest, permissions).unwrap();
        setup.publish_file(&source, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new");
        assert_eq!(fs::read(&live).unwrap(), b"old");
    }
}

#[cfg(any(test, not(feature = "previews")))]
pub(super) struct Setup<'a> {
    root: &'a Path,
    identity: String,
    existing: bool,
    pub(super) recovering: bool,
    new_owner: Option<File>,
    _root: File,
    _package: File,
}

#[cfg(any(test, not(feature = "previews")))]
impl<'a> Setup<'a> {
    pub(super) fn recover(
        root: &'a Path,
        allowed: impl Fn(&Path) -> bool,
    ) -> Result<Self, &'static str> {
        let (handle, identity) = directory(root)?;
        let (package, _) = directory(&root.join("package"))?;
        if !allowed(root) {
            return Err(FOREIGN);
        }
        Ok(Self {
            root,
            identity,
            existing: true,
            recovering: true,
            new_owner: None,
            _root: handle,
            _package: package,
        })
    }

    pub(super) fn begin(root: &'a Path) -> Result<Self, &'static str> {
        check_destination(root)?;
        if absent(root) {
            fs::create_dir(root).map_err(|_| DISK_FAILED)?;
        }
        let (root_handle, identity) = directory(root)?;
        let dir = root.join("package");
        if absent(&dir) {
            only_packages(root)?;
            fs::create_dir(&dir).map_err(|_| DISK_FAILED)?;
        }
        let (package, _) = directory(&dir)?;
        let existing = evidence(&dir, &identity);
        if !existing {
            only_packages(root)?;
            cache_only(&dir)?;
        }
        Ok(Self {
            root,
            identity,
            existing,
            recovering: false,
            new_owner: None,
            _root: root_handle,
            _package: package,
        })
    }

    fn new_metadata(path: &Path, bytes: &[u8]) -> Result<File, &'static str> {
        let parent = path.parent().ok_or(DISK_FAILED)?;
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| DISK_FAILED)?;
        file.write_all(bytes).map_err(|_| DISK_FAILED)?;
        file.as_file().sync_all().map_err(|_| DISK_FAILED)?;
        file.persist_noclobber(path).map_err(|_| DISK_FAILED)
    }

    fn publication_failed(&self, path: &Path) -> &'static str {
        if absent(path) {
            return DISK_FAILED;
        }
        // A late destination is not an interrupted DASH write. Revoke only
        // our own new binding by handle. An empty binding also blocks the
        // legacy receipt fallback if the race happened at the last rename.
        if let Some(owner) = &self.new_owner {
            if owner.set_len(0).and_then(|_| owner.sync_all()).is_err() {
                return DISK_FAILED;
            }
        }
        FOREIGN
    }

    pub(super) fn publish_metadata(&self, path: &Path, bytes: &[u8]) -> Result<(), &'static str> {
        if self.existing {
            crate::install::write_metadata(path, bytes).map_err(|_| DISK_FAILED)
        } else {
            Self::new_metadata(path, bytes)
                .map(drop)
                .map_err(|_| self.publication_failed(path))
        }
    }

    pub(super) fn publish_file(&self, from: &Path, to: &Path) -> Result<(), &'static str> {
        if self.existing {
            for attempt in 0..10 {
                // Recovery uses the same replacement path. Recheck every
                // retry, including when a previously absent name appears.
                let existing = !absent(to);
                if existing && !single_file(to) {
                    return Err(FOREIGN);
                }
                match fs::rename(from, to) {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        let raw = e.raw_os_error();
                        let transient = e.kind() == std::io::ErrorKind::PermissionDenied
                            || matches!(raw, Some(5 | 32 | 33));
                        if !transient || attempt == 9 {
                            break;
                        }
                        if existing && e.kind() == std::io::ErrorKind::PermissionDenied {
                            // Never change permissions by path after a failed
                            // rename. The helper validates the handle again.
                            let _ = crate::install::clear_partial_readonly(to);
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
            }
            return Err(DISK_FAILED);
        }
        use windows_sys::Win32::Storage::FileSystem::DELETE;
        let file = File::options()
            .access_mode(DELETE | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(from)
            .map_err(|_| DISK_FAILED)?;
        if crate::install::file_info(&file)
            .map_err(|_| DISK_FAILED)?
            .nNumberOfLinks
            != 1
        {
            return Err(DISK_FAILED);
        }
        crate::install::rename_open(&file, to).map_err(|_| self.publication_failed(to))
    }

    pub(super) fn before_publication(&mut self) -> Result<(), &'static str> {
        let dir = self.root.join("package");
        if !crate::install::is_local_folder(&dir) {
            return Err(DISK_FAILED);
        }
        let owner = dir.join(OWNER);
        if self.recovering {
            if !legacy_layout(self.root) {
                return Err(FOREIGN);
            }
            // An interruption before the owner is committed still leaves a
            // recoverable legacy layout, never a launchable partial install.
            mark_pending(&dir.join(PENDING))?;
        } else if self.existing {
            if !evidence(&dir, &self.identity) {
                return Err(FOREIGN);
            }
            if !absent(&owner) {
                return Ok(());
            }
        } else {
            only_packages(self.root)?;
            cache_only(&dir)?;
            if !absent(&owner) || !pending_flag(&dir.join(PENDING)) {
                return Err(FOREIGN);
            }
        }
        // A competing file appearing after validation must win this race.
        self.new_owner = Some(Self::new_metadata(&owner, self.identity.as_bytes())?);
        Ok(())
    }
}
