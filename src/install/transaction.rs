//! A single write-ahead journal covers the short publication phase of all
//! operations. The atomic game record, including the transaction ID, is the
//! commit marker. Interrupted downloads never change the live installation.
use super::*;
use std::{
    io::ErrorKind,
    mem::size_of,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    sync::Mutex,
};
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, FileRenameInfo, MoveFileExW, SetFileInformationByHandle, DELETE,
    FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_RENAME_INFO,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_WRITE_ATTRIBUTES, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

const RECOVERY: &str =
    "Не удалось восстановить файлы. Закройте игру и перезапустите DASH. Резервные копии сохранены";
pub(super) static PUBLICATION: Mutex<()> = Mutex::new(());

fn nonce() -> String {
    format!(
        "{:x}-{:x}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}

// std::fs::rename can overwrite a file that appeared after the preflight.
// Replacement is permitted only for DASH's own metadata.
fn rename(from: &Path, to: &Path, replace: bool) -> Result<()> {
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let mut flags = MOVEFILE_WRITE_THROUGH;
    if replace {
        flags |= MOVEFILE_REPLACE_EXISTING;
    }
    if unsafe { MoveFileExW(wide(from).as_ptr(), wide(to).as_ptr(), flags) } == 0 {
        return Err("Не удалось переместить файл. Закройте игру и проверьте доступ к диску");
    }
    Ok(())
}

pub(super) fn write(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    let root = path.parent().ok_or(PATH_ERROR)?;
    storage::check_root(root)?;
    checked(root, Path::new(path.file_name().ok_or(PATH_ERROR)?))?;
    fs::create_dir_all(root).map_err(|_| DISK_ERROR)?;
    let temp = root.join(format!("{}.writing", nonce()));
    let mut file = fs::File::create_new(&temp).map_err(|_| DISK_ERROR)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result
        .map_err(|_| DISK_ERROR)
        .and_then(|_| rename(&temp, path, replace));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(super) fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let meta = fs::symlink_metadata(path).map_err(|_| DISK_ERROR)?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
        return Err(PATH_ERROR);
    }
    let reader = std::io::BufReader::new(fs::File::open(path).map_err(|_| DISK_ERROR)?);
    serde_json::from_reader(reader).map_err(|_| PATH_ERROR)
}

pub(super) fn record(root: &Path, target: &Target) -> Result<Option<Record>> {
    storage::check_root(root)?;
    let path = root.join(format!("{}.json", key(target)));
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(DISK_ERROR),
        Ok(_) => {
            let record: Record = read(&path)?;
            if record.target != *target {
                return Err(PATH_ERROR);
            }
            Ok(Some(record))
        }
    }
}

fn pending(root: &Path, target: &Target) -> PathBuf {
    root.join(format!("{}.txn", key(target)))
}

pub(super) fn ready(target: &Target) -> Result<()> {
    ready_at(&registry(), target)
}

pub(super) fn ready_at(root: &Path, target: &Target) -> Result<()> {
    storage::check_root(root)?;
    if key(target).is_empty() || pending(root, target).try_exists().map_err(|_| DISK_ERROR)? {
        return Err(RECOVERY);
    }
    Ok(())
}

pub(super) fn stage(dir: &Path, target: &Target) -> Result<PathBuf> {
    checked(dir, Path::new(&format!(".dash-{}.partial", key(target))))
}

mod steam_files;
pub(super) mod removal;
#[cfg(any(test, not(feature = "previews")))]
mod steam_busy;

type Stamp = (u64, String);

#[derive(Serialize, Deserialize)]
pub(super) struct Change {
    pub path: PathBuf,
    pub existed: bool,
    // Missing old hashes are expected when importing files from another client.
    // Such files must never be discarded.
    pub original: Option<Stamp>,
    pub incoming: Option<Stamp>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Journal {
    id: String,
    target: Target,
    source: PathBuf,
    // Same directory means update, different directory means move, None means remove.
    destination: Option<PathBuf>,
    changes: Vec<Change>,
    #[serde(default, skip_serializing_if = "removal::Plan::is_empty")]
    deferred: removal::Plan,
}

// File identity survives a same-volume rename. Content equality alone cannot
// distinguish a replacement created at the live path during an interruption.
type FileId = [u32; 3];

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
struct Ids {
    old: Option<FileId>,
    new: Option<FileId>,
}

#[derive(Serialize, Deserialize)]
struct Pending<J> {
    #[serde(flatten)]
    journal: J,
    // Existing journals predate identity tracking and retain their hash checks.
    #[serde(default)]
    ids: Vec<Ids>,
}

// Deny writes, deletes and renames by other handles from verification through
// the operation. Neither rename nor deletion resolves the source path again.
struct Locked {
    file: fs::File,
    id: FileId,
    len: u64,
}

// Incoming handles are process-local. Only the identity proofs belong in
// the recovery journal. Keep the handles from the full hash through commit.
struct Prepared<'a> {
    operation: Pending<&'a Journal>,
    incoming: Vec<Option<Locked>>,
}

// Only originals verified immediately before the rename qualify. Hold a
// bounded set through commit so large moves and removals avoid a second scan.
type VerifiedBackups = std::collections::BTreeMap<usize, Locked>;

// Windows can give consecutive writes identical timestamps. Keep a bounded
// number of already-verified large game archives open for reading. For every
// other reused file validate its contents again under the commit lock.
const KEEP_OPEN_SIZE: u64 = 8 * 1024 * 1024;
const MAX_PINNED: usize = 256;

#[derive(Default)]
pub(super) struct Payload {
    pub inventory: Inventory,
    pub epic_packages: epic::Packages,
    reused: std::collections::BTreeMap<PathBuf, Option<Locked>>,
    pinned: std::collections::BTreeSet<(u64, PathBuf)>,
    // Unchanged Steam data is outside the patch. This is not a checksum:
    // explicit integrity checks always use examine(), even for these paths.
    unchanged: std::collections::BTreeMap<PathBuf, (FileId, FileTimes)>,
    steam_files: steam_files::Snapshot,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct FileTimes([i64; 3]);

impl FileTimes {
    pub(super) fn read(file: &fs::File) -> Option<Self> {
        use windows_sys::Win32::Storage::FileSystem::{
            FileBasicInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO,
        };
        let mut info = FILE_BASIC_INFO::default();
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(), FileBasicInfo,
                std::ptr::from_mut(&mut info).cast(), size_of::<FILE_BASIC_INFO>() as u32,
            )
        };
        let times = [info.CreationTime, info.LastWriteTime, info.ChangeTime];
        (ok != 0 && times.iter().all(|t| *t > 0)).then_some(Self(times))
    }

    fn precedes(self, installed: std::time::SystemTime) -> bool {
        let Ok(elapsed) = installed.duration_since(std::time::UNIX_EPOCH) else {
            return false;
        };
        let cutoff = elapsed.as_nanos() / 100 + 116_444_736_000_000_000;
        self.0.iter().all(|&t| t > 0 && (t as u128) < cutoff)
    }
}

fn is_asset_container(rel: &Path, size: u64) -> bool {
    if size == 0 {
        return false;
    }
    let ext = rel.extension().and_then(|s| s.to_str()).unwrap_or_default();
    // Generic .bin files, including game-specific indexes, can contain
    // executable data. Only a compound bundle extension identifies an asset.
    if ext.eq_ignore_ascii_case("bin") {
        return rel.file_stem().and_then(|s| Path::new(s).extension())
            .is_some_and(|s| s.eq_ignore_ascii_case("bundle"));
    }
    matches!(ext.to_ascii_lowercase().as_str(),
        "pak" | "vpk" | "ucas" | "utoc" | "bundle" | "ggpk" | "archive"
        | "pck" | "rpf" | "bsa" | "ba2" | "forge" | "cas" | "cpk" | "assets"
        | "res" | "resource" | "wem" | "bank" | "bnk" | "bik" | "bk2" | "webm"
        | "mp4" | "dds" | "ogg" | "wav" | "texture" | "stream" | "idx")
}

impl Payload {
    // Keep the largest archives regardless of manifest order. Eviction only
    // releases the read lock, leaving the full hash check due at commit.
    fn keep_verified(&mut self, rel: &Path, file: Locked, limit: usize) {
        let pin = file.len >= KEEP_OPEN_SIZE
            && (self.pinned.len() < limit
                || self.pinned.first().is_some_and(|(len, _)| *len < file.len));
        if pin {
            if self.pinned.len() == limit {
                if let Some((_, old)) = self.pinned.pop_first() {
                    self.reused.insert(old, None);
                }
            }
            self.pinned.insert((file.len, rel.to_owned()));
        }
        self.reused.insert(rel.to_owned(), pin.then_some(file));
    }

    // Only ordinary asset containers with matching old and new manifest
    // entries qualify. Never trust metadata for code, launchers or scripts.
    pub fn reuse_steam_data(
        &mut self,
        root: &Path,
        rel: &Path,
        size: u64,
        hash: &str,
        installed: std::time::SystemTime,
        p: &Progress,
    ) -> Result<bool> {
        p.check()?;
        if !is_asset_container(rel, size) {
            return Ok(false);
        }
        let Some((id, times)) = self.steam_files.take(root, rel, size) else {
            return Ok(false);
        };
        if !times.precedes(installed) {
            return Ok(false);
        }
        self.inventory.insert(rel.to_owned(), (size, hash.to_owned()));
        self.unchanged.insert(rel.to_owned(), (id, times));
        Ok(true)
    }

    pub fn examine(
        &mut self,
        rel: &Path,
        file: &Path,
        size: u64,
        hash: &str,
        p: &Progress,
    ) -> Result<bool> {
        p.check()?;
        self.inventory
            .insert(rel.to_owned(), (size, hash.to_owned()));
        self.unchanged.remove(rel);
        if let Some(Some(file)) = self.reused.remove(rel) {
            self.pinned.remove(&(file.len, rel.to_owned()));
        }
        if !file.try_exists().map_err(|_| DISK_ERROR)? {
            return Ok(false);
        }
        let mut current = Locked::open(file, None, false)?;
        if current.len != size {
            return Ok(false);
        }
        // This first pass is sequential. Report the offset even for a
        // multi-gigabyte file, but credit completion only after a match.
        // Later rereads under the publication lock only count as disk I/O.
        let base = p.done.load(Ordering::Relaxed).max(p.scanning.load(Ordering::Relaxed));
        let start = p.processed.load(Ordering::Relaxed);
        if !matches_contents_while(&mut current.file, hash, Some(&p.processed), || {
            p.check()?;
            let offset = p.processed.load(Ordering::Relaxed).saturating_sub(start);
            p.scanning
                .fetch_max(base.saturating_add(offset), Ordering::Relaxed);
            Ok(())
        })? {
            return Ok(false);
        }
        self.keep_verified(rel, current, MAX_PINNED);
        Ok(true)
    }

    pub fn lock_reused(&self, root: &Path, p: &Progress) -> Result<Vec<fs::File>> {
        let mut guard = Vec::with_capacity(self.reused.len());
        for (rel, pinned) in &self.reused {
            p.check()?;
            let id = pinned.as_ref().map(|file| file.id);
            let mut current = Locked::open(&checked(root, rel)?, id, false)?;
            if pinned.is_none() {
                current.verify(self.inventory.get(rel).ok_or(PATH_ERROR)?, Some(p))?;
            }
            guard.push(current.file);
        }
        // Like DepotDownloader, unchanged manifest entries are not part of
        // the transaction. We never write, remove or move these assets. A
        // fresh NTFS listing detects changes during transfer without holding
        // tens of thousands of handles. Every file touched by the journal
        // still needs its locked handle and full content check.
        let mut snapshot = steam_files::Snapshot::default();
        for (rel, &stamp) in &self.unchanged {
            p.check()?;
            let size = self.inventory.get(rel).ok_or(PATH_ERROR)?.0;
            if snapshot.take(root, rel, size) != Some(stamp) {
                return Err("Файлы игры изменились во время обновления. Повторите проверку.");
            }
        }
        Ok(guard)
    }
}

impl Locked {
    fn open(path: &Path, expected: Option<FileId>, modify: bool) -> Result<Self> {
        let access = FILE_GENERIC_READ | if modify { DELETE | FILE_WRITE_ATTRIBUTES } else { 0 };
        Self::open_with_access(path, expected, access)
    }

    fn open_with_access(path: &Path, expected: Option<FileId>, access: u32) -> Result<Self> {
        let file = fs::OpenOptions::new()
            .access_mode(access)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| DISK_ERROR)?;
        let info = file_info(&file).map_err(|_| DISK_ERROR)?;
        let id = [
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ];
        if info.nNumberOfLinks != 1 || expected.is_some_and(|old| old != id) {
            return Err(RECOVERY);
        }
        let len = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
        Ok(Self { file, id, len })
    }

    fn verify(&mut self, stamp: &Stamp, progress: Option<&Progress>) -> Result<()> {
        if self.len != stamp.0 || !matches_contents(&mut self.file, &stamp.1, progress)? {
            return Err("Файлы изменились во время операции");
        }
        Ok(())
    }

    // The verified incoming handle still denies writes and renames. Confirm
    // its published path resolves to that exact file before deleting a backup.
    // The second handle must share the DELETE access used by the first rename.
    fn confirms_path(&self, path: &Path) -> Result<()> {
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| DISK_ERROR)?;
        let info = file_info(&handle).map_err(|_| DISK_ERROR)?;
        if info.nNumberOfLinks != 1
            || self.id
                != [
                    info.dwVolumeSerialNumber,
                    info.nFileIndexHigh,
                    info.nFileIndexLow,
                ]
        {
            return Err(RECOVERY);
        }
        Ok(())
    }

    fn move_to(&self, to: &Path) -> Result<()> {
        rename_to(&self.file, to, true)
    }

    fn discard(self) -> Result<()> {
        discard_open(&self.file)
    }
}

// Operate on the exact file that was opened. Callers create or validate the
// destination directory before the rename. Existing names are never replaced.
pub(crate) fn rename_open(file: &fs::File, to: &Path) -> Result<()> {
    rename_to(file, to, false)
}

fn rename_to(file: &fs::File, to: &Path, create_dirs: bool) -> Result<()> {
    let name: Vec<_> = to
        .as_os_str()
        .encode_wide()
        .map(|c| if c == b'/' as u16 { b'\\' as u16 } else { c })
        .collect();
    if !to.is_absolute() || name.len() >= 32767 || name.contains(&0) {
        return Err(PATH_ERROR);
    }
    if create_dirs {
        fs::create_dir_all(to.parent().ok_or(PATH_ERROR)?).map_err(|_| DISK_ERROR)?;
    }
    let bytes = name.len() * size_of::<u16>();
    let len = size_of::<FILE_RENAME_INFO>() + bytes;
    // A zero-initialized, pointer-aligned buffer holds the variable-length
    // FILE_RENAME_INFO. ReplaceIfExists stays false, including on rollback.
    let mut buffer = vec![0usize; len.div_ceil(size_of::<usize>())];
    let ptr = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    let ok = unsafe {
        (*ptr).FileNameLength = bytes as u32;
        let dest = ptr
            .cast::<u8>()
            .add(std::mem::offset_of!(FILE_RENAME_INFO, FileName));
        std::ptr::copy_nonoverlapping(name.as_ptr(), dest.cast::<u16>(), name.len());
        SetFileInformationByHandle(file.as_raw_handle(), FileRenameInfo, ptr.cast(), len as u32)
    };
    if ok == 0 {
        return Err("Не удалось переместить файл. Закройте игру и проверьте доступ к диску");
    }
    Ok(())
}

pub(crate) fn clear_readonly_handle(file: &fs::File) {
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, GetFileInformationByHandleEx, SetFileInformationByHandle,
        FILE_ATTRIBUTE_READONLY, FILE_BASIC_INFO,
    };
    let mut basic = FILE_BASIC_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            std::ptr::from_mut(&mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    if ok != 0 && (basic.FileAttributes & FILE_ATTRIBUTE_READONLY) != 0 {
        basic.FileAttributes &= !FILE_ATTRIBUTE_READONLY;
        if basic.FileAttributes == 0 {
            basic.FileAttributes =
                windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
        }
        unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileBasicInfo,
                std::ptr::from_ref(&basic).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            );
        }
    }
}

pub(crate) fn discard_open(file: &fs::File) -> Result<()> {
    // Handle FILE_ATTRIBUTE_READONLY safely so read-only files in updates and
    // uninstalls do not fail with ERROR_ACCESS_DENIED and leak into .dash-backup-*.
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // Mark only the open file for deletion on close.
    let mark = || unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if mark() == 0 {
        clear_readonly_handle(file);
        if mark() == 0 {
            return Err(DISK_ERROR);
        }
    }
    Ok(())
}

fn remove_empty_parents(file: &Path, root: &Path) {
    for parent in file.ancestors().skip(1) {
        if !parent.starts_with(root) || fs::remove_dir(parent).is_err() {
            break;
        }
    }
}

impl Journal {
    pub fn new(
        target: &Target,
        source: &Path,
        destination: Option<&Path>,
        changes: Vec<Change>,
    ) -> Self {
        Self {
            id: nonce(),
            target: target.clone(),
            source: source.to_owned(),
            destination: destination.map(Path::to_owned),
            changes,
            deferred: removal::Plan::default(),
        }
    }

    pub(super) fn with_removal(mut self, plan: removal::Plan) -> Self {
        self.deferred = plan.into_journal();
        self
    }

    fn backup_name(&self) -> String {
        format!(".dash-backup-{}", self.id)
    }

    fn backup(&self) -> Result<PathBuf> {
        checked(&self.source, Path::new(&self.backup_name()))
    }

    fn check_clients(&self) -> Result<()> {
        #[cfg(not(any(test, feature = "previews")))]
        if let Target::Steam(app) = self.target {
            if steam_busy::busy(app, &self.source, self.destination.as_deref(), || {
                crate::native::steam_client::game_writer(app)
            }) {
                return Err(BUSY);
            }
        }
        #[cfg(not(any(test, feature = "previews")))]
        {
            let active = match self.destination.as_deref() {
                Some(dir) if !library::discovery::same_folder(dir, &self.source) => {
                    crate::native::active_any(&[&self.source, dir])
                }
                _ => crate::native::active(&self.source),
            };
            if active {
                return Err(BUSY);
            }
        }
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        if self.id.is_empty()
            || self.id.len() > 64
            || !self.id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
            || key(&self.target).is_empty()
        {
            return Err(PATH_ERROR);
        }
        storage::check_root(&self.source)?;
        epic::check_write_root(&self.source)?;
        if !self.source.is_dir() {
            return Err(DISK_ERROR);
        }
        if let Some(dir) = &self.destination {
            storage::check_root(dir)?;
            epic::check_write_root(dir)?;
        }
        let steam = steam_protection::Guard::new(&self.source, self.destination.as_deref())?;
        self.check_clients()?;
        if !self.deferred.is_empty() {
            if self.destination.is_some() {
                return Err(PATH_ERROR);
            }
            self.deferred.validate(&self.source, &steam)?;
        }
        let update = self.destination.as_ref() == Some(&self.source);
        for c in &self.changes {
            if relative(c.path.to_str().ok_or(PATH_ERROR)?)? != c.path
                || (!update && c.incoming.is_some() != self.destination.is_some())
                || ((!update || c.incoming.is_none()) && (!c.existed || c.original.is_none()))
            {
                return Err(PATH_ERROR);
            }
            epic::check_change(&self.source, self.destination.as_deref(), &c.path)?;
            steam.check_change(&c.path)?;
        }
        Ok(())
    }

    pub(super) fn plan_update(
        &mut self,
        previous: Option<&Inventory>,
        payload: &Payload,
        p: &Progress,
    ) -> Result<()> {
        // Account for the new manifest first. retired() budgets the old
        // candidates separately, before hashing any of them.
        self.measure_patch(payload, p);
        if let Some(old) = previous {
            self.changes
                .extend(storage::retired(&self.source, old, &payload.inventory, p)?);
        }
        Ok(())
    }

    // Count each planned read, including the final check of the original
    // before removing its backup. Unknown originals are always retained.
    fn measure_patch(&self, payload: &Payload, p: &Progress) {
        let changed = self.changes.iter().flat_map(|change| {
            let old = change.original.as_ref().filter(|_| change.existed);
            let before_move =
                change.incoming.is_none() || self.destination.as_ref() != Some(&self.source);
            [change.incoming.as_ref(), old.filter(|_| before_move), old]
                .into_iter()
                .flatten()
                .map(|stamp| stamp.0)
        });
        let unpinned = payload.reused.iter().filter_map(|(path, lock)| {
            if lock.is_some() {
                return None;
            }
            payload.inventory.get(path).map(|stamp| stamp.0)
        });
        if let Some(total) = changed
            .chain(unpinned)
            .try_fold(0u64, u64::checked_add)
            .filter(|n| *n > 0)
        {
            let _ = p
                .apply_plan
                .set((p.processed.load(Ordering::Relaxed), total.into()));
        }
    }

    fn prepare(&self, p: &Progress) -> Result<Prepared<'_>> {
        let mut ids = Vec::with_capacity(self.changes.len());
        let mut incoming = Vec::with_capacity(self.changes.len());
        for change in &self.changes {
            p.check()?;
            let mut proof = Ids::default();
            if change.existed {
                let file = checked(&self.source, &change.path)?;
                proof.old = Some(Locked::open(&file, None, false)?.id);
            }
            let verified = if let (Some(dir), Some(stamp)) = (&self.destination, &change.incoming) {
                let partial = checked(&stage(dir, &self.target)?, &change.path)?;
                let mut file = Locked::open(&partial, None, true)?;
                file.verify(stamp, Some(p))?;
                proof.new = Some(file.id);
                Some(file)
            } else {
                None
            };
            incoming.push(verified);
            ids.push(proof);
        }
        Ok(Prepared {
            operation: Pending { journal: self, ids },
            incoming,
        })
    }

    fn apply(&self, p: &Progress, prepared: &Prepared<'_>) -> Result<VerifiedBackups> {
        let ids = &prepared.operation.ids;
        if ids.len() != self.changes.len() || prepared.incoming.len() != ids.len() {
            return Err(RECOVERY);
        }
        let backup = self.backup()?;
        let mut verified = VerifiedBackups::new();
        if self.changes.iter().any(|change| change.existed) {
            fs::create_dir(&backup).map_err(|_| DISK_ERROR)?;
        }
        // Pass 1: move all retired/replaced existing files to backup FIRST so
        // file <-> directory transitions (e.g. file `foo` replaced by `foo/bar`
        // or dir `foo/old` replaced by file `foo`) never collide.
        let moving = self.destination.as_ref().is_some_and(|dir| dir != &self.source);
        if self.destination.is_none() && !self.changes.is_empty() {
            p.removal_stage("Сверка файлов", self.changes.len());
        }
        for (i, (change, proof)) in self.changes.iter().zip(ids).enumerate() {
            p.check()?;
            if change.existed {
                let path = checked(&self.source, &change.path)?;
                let keep_source = moving && storage::save_path(&change.path);
                let mut old = Locked::open(&path, proof.old, !keep_source)?;
                let verify = change.incoming.is_none() || moving;
                if verify {
                    old.verify(change.original.as_ref().ok_or(PATH_ERROR)?, Some(p))?;
                }
                // A depot can include a default save. Publish the verified copy,
                // but never remove the player's original from the source.
                if keep_source {
                    continue;
                }
                old.move_to(&checked(&backup, &change.path)?)?;
                if verify && old.len >= KEEP_OPEN_SIZE && verified.len() < MAX_PINNED {
                    verified.insert(i, old);
                }
                if change.incoming.is_none() {
                    remove_empty_parents(&path, &self.source);
                }
            }
            if self.destination.is_none() {
                p.removal_advanced();
            }
        }
        // Pass 2: move all incoming staged files into place.
        for (change, incoming) in self.changes.iter().zip(&prepared.incoming) {
            p.check()?;
            if let Some(file) = incoming {
                let dir = self.destination.as_ref().ok_or(RECOVERY)?;
                file.move_to(&checked(dir, &change.path)?)?;
            }
        }
        p.check()?;
        Ok(verified)
    }

    // Idempotent, including another interruption during recovery. Never replace
    // an occupied path, and never move a changed live file out of the way.
    // Symmetric 2-pass rollback (undo incoming moves before restoring originals)
    // so file <-> directory transitions never collide.
    fn rollback(&self, ids: &[Ids]) -> Result<()> {
        let backup = self.backup()?;
        // Pass 1: move all incoming files back to stage and prune empty parents.
        for (i, change) in self.changes.iter().enumerate().rev() {
            let proof = ids.get(i).copied().unwrap_or_default();
            if let (Some(dir), Some(stamp)) = (&self.destination, &change.incoming) {
                let partial = checked(&stage(dir, &self.target)?, &change.path)?;
                let live = checked(dir, &change.path)?;
                if !partial.try_exists().map_err(|_| DISK_ERROR)?
                    && live.try_exists().map_err(|_| DISK_ERROR)?
                {
                    let mut file = Locked::open(&live, proof.new, true)?;
                    file.verify(stamp, None)?;
                    file.move_to(&partial)?;
                    remove_empty_parents(&live, dir);
                }
            }
        }
        // Pass 2: restore all original files from backup.
        for (i, change) in self.changes.iter().enumerate().rev() {
            let proof = ids.get(i).copied().unwrap_or_default();
            let saved = checked(&backup, &change.path)?;
            if change.existed && saved.try_exists().map_err(|_| DISK_ERROR)? {
                let original = Locked::open(&saved, proof.old, true)?;
                original.move_to(&checked(&self.source, &change.path)?)?;
                remove_empty_parents(&saved, &backup);
            }
        }
        let _ = fs::remove_dir(backup);
        Ok(())
    }

    // Hold both files until the verified backup has been closed. A modified
    // original, an imported file or a damaged replacement keeps its backup.
    fn discard_backup(
        &self,
        change: &Change,
        saved: &Path,
        proof: Ids,
        verified: Option<Locked>,
        held: Option<&Locked>,
        processed: Option<&AtomicU64>,
    ) -> Result<()> {
        let stamp = change.original.as_ref().ok_or(RECOVERY)?;
        let old = if let Some(old) = verified {
            if proof.old != Some(old.id) || old.len != stamp.0 {
                return Err(RECOVERY);
            }
            old.confirms_path(saved)?;
            old
        } else {
            // Recovery, replacements and unpinned files need a fresh hash.
            // A late pause/cancel must not interrupt committed cleanup.
            let mut old = Locked::open(saved, proof.old, true)?;
            if old.len != stamp.0
                || !matches_contents_while(&mut old.file, &stamp.1, processed, || Ok(()))?
            {
                return Err(RECOVERY);
            }
            old
        };
        if let Some(incoming) = &change.incoming {
            let dir = self.destination.as_ref().ok_or(RECOVERY)?;
            let path = checked(dir, &change.path)?;
            if let Some(locked) = held {
                if proof.new != Some(locked.id) || locked.len != incoming.0 {
                    return Err(RECOVERY);
                }
                locked.confirms_path(&path)?;
            } else {
                // Crash recovery has no proof of uninterrupted ownership.
                let mut live = Locked::open(&path, proof.new, false)?;
                live.verify(incoming, None)?;
                return old.discard();
            }
        }
        old.discard()
    }

    fn finish(
        &self,
        ids: &[Ids],
        current: Option<(&Prepared<'_>, &Progress, VerifiedBackups)>,
    ) -> Result<bool> {
        let backup = self.backup()?;
        let (incoming, progress, mut verified) = match current {
            Some((prepared, p, backups)) => (Some(&prepared.incoming), Some(p), backups),
            None => (None, None, VerifiedBackups::new()),
        };
        let mut kept = false;
        for (i, change) in self.changes.iter().enumerate() {
            if change.existed {
                let saved = checked(&backup, &change.path)?;
                let processed = progress.map(|p| &p.processed);
                let before = processed.map(|io| io.load(Ordering::Relaxed));
                if saved.try_exists().map_err(|_| DISK_ERROR)? {
                    let proof = ids.get(i).copied().unwrap_or_default();
                    let held = incoming.and_then(|files| files[i].as_ref());
                    if self
                        .discard_backup(change, &saved, proof, verified.remove(&i), held, processed)
                        .is_err()
                    {
                        kept = true;
                    } else {
                        remove_empty_parents(&saved, &backup);
                    }
                }
                // Pinned, modified or missing originals may need no read at all.
                // Shrink the remaining plan instead of crediting unread bytes.
                if let (Some(p), Some(start), Some((size, _))) =
                    (progress, before, &change.original)
                {
                    let read = p.processed.load(Ordering::Relaxed).saturating_sub(start);
                    if let Some((_, total)) = p.apply_plan.get().filter(|_| read < *size) {
                        total.fetch_sub(size - read, Ordering::Relaxed);
                    }
                }
            }
            if let (Some(dir), Some(_)) = (&self.destination, &change.incoming) {
                let stage_dir = stage(dir, &self.target)?;
                remove_empty_parents(&checked(&stage_dir, &change.path)?, &stage_dir);
            }
            if let (None, Some(p)) = (&self.destination, progress) {
                p.removal_advanced();
            }
        }
        let _ = fs::remove_dir(backup);
        if self.destination.as_ref().is_some_and(|dir| dir != &self.source) {
            removal::prune(
                &self.source,
                self.changes.iter().map(|change| change.path.as_path()),
            );
        }
        Ok(kept)
    }

    pub fn execute(
        &self,
        root: &Path,
        p: &Progress,
        commit: impl FnOnce(&str) -> Result<()>,
    ) -> Result<()> {
        let _lock = PUBLICATION.lock().unwrap_or_else(|e| e.into_inner());
        self.validate()?;
        p.check()?;
        let path = pending(root, &self.target);
        if self.backup()?.try_exists().map_err(|_| DISK_ERROR)? {
            return Err(RECOVERY);
        }
        let prepared = self.prepare(p)?;
        let operation = &prepared.operation;
        // A game or another launcher may have started during a long scan.
        // Recheck the live roots before making the first persistent change.
        if prepared.incoming.iter().any(Option::is_some) {
            self.validate()?;
        } else {
            self.check_clients()?;
        }
        // Resolve a racing pause before creating the durable journal.
        p.begin_publication()?;
        write(
            &path,
            &serde_json::to_vec(operation).map_err(|_| PATH_ERROR)?,
            false,
        )?;
        let result = self.apply(p, &prepared).and_then(|verified| {
            p.check()?;
            self.check_clients()?;
            commit(&self.id)?;
            if self.destination.is_none() {
                p.removal_stage("Удаление файлов", self.deferred.len() + self.changes.len());
            }
            self.deferred.discard(&self.source, Some(p));
            Ok(verified)
        });
        let result = match result {
            Ok(verified) => match self.finish(&operation.ids, Some((&prepared, p, verified))) {
                Ok(false) => Ok(()),
                Ok(true) => {
                    let _ = p.backup_note.set(format!(
                        "Исходные файлы сохранены в папке {}",
                        self.backup_name()
                    ));
                    Ok(())
                }
                Err(_) => {
                    let _ = p.backup_note.set(
                        "Очистка временных файлов продолжится при следующем запуске DASH".into(),
                    );
                    return Ok(()); // Committed. Complete cleanup at next startup.
                }
            },
            Err(error) => {
                // Rollback needs exclusive access to move verified files back.
                drop(prepared.incoming);
                if self.rollback(&operation.ids).is_err() {
                    return Err(RECOVERY);
                }
                Err(error)
            }
        };
        // Retry briefly on transient AV/Defender locks so a committed install
        // does not leave a stale .txn file blocking launch until restart.
        let mut removed = false;
        for attempt in 0..3 {
            match fs::remove_file(&path) {
                Ok(()) => {
                    removed = true;
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    removed = true;
                    break;
                }
                Err(_) if attempt < 2 => {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(_) => break,
            }
        }
        if !removed && result.is_err() {
            return Err(RECOVERY);
        }
        result
    }
}

fn recover(root: &Path, path: &Path) -> Result<()> {
    let Pending { journal, ids }: Pending<Journal> = read(path)?;
    journal.validate()?;
    let ids_valid = ids.is_empty()
        || (ids.len() == journal.changes.len()
            && ids.iter().zip(&journal.changes).all(|(proof, change)| {
                proof.old.is_some() == change.existed
                    && proof.new.is_some() == change.incoming.is_some()
            }));
    if path != pending(root, &journal.target) || !ids_valid {
        return Err(PATH_ERROR);
    }
    if let Some(marker) = record(root, &journal.target)?.filter(|r| r.transaction == journal.id) {
        // A store may reinstall the game while DASH is down. Even unchanged
        // archives may belong to that new installation. In doubt leave them.
        if !journal.deferred.is_empty()
            && marker.removed
            && marker.index.is_empty()
            && marker.directory == journal.source
            && removal::still_removed(&marker)
            && storage::exclusive_import(root, &marker).is_ok()
        {
            journal.deferred.discard(&journal.source, None);
        }
        journal.finish(&ids, None)?;
    } else {
        journal.rollback(&ids)?;
    }
    fs::remove_file(path).map_err(|_| RECOVERY)
}

#[cfg(not(any(test, feature = "previews")))]
pub(super) fn recover_pending(root: &Path) {
    let _lock = PUBLICATION.lock().unwrap_or_else(|e| e.into_inner());
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|s| s == "txn") && recover(root, &path).is_err() {
            crate::native::log(RECOVERY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::tests::progress;

    #[test]
    fn discard_open_removes_readonly_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ro.dat");
        fs::write(&path, b"readonly").unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&path, perms).unwrap();
        let file = Locked::open(&path, None, true).unwrap().file;
        discard_open(&file).unwrap();
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn cleanup_cancelled_stage_removes_readonly_partial_and_empty_dir() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("steam-999999");
        let target = Target::Steam(999999);
        let stage_dir = stage(&game, &target).unwrap();
        fs::create_dir_all(stage_dir.join("sub")).unwrap();
        let partial = stage_dir.join("sub/big.pak");
        fs::write(&partial, b"partial").unwrap();
        let mut perms = fs::metadata(&partial).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&partial, perms).unwrap();
        cleanup_cancelled_stage(&target, &game, true);
        assert!(!stage_dir.exists());
        assert!(!game.exists());
    }

    #[test]
    fn two_pass_apply_and_rollback_support_file_to_dir_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        fs::create_dir_all(&root).unwrap();
        let target = Target::Steam(888888);
        let stage_dir = stage(&root, &target).unwrap();
        fs::create_dir_all(stage_dir.join("data")).unwrap();
        let old_bytes = b"old-file";
        let new_bytes = b"new-inner";
        fs::write(root.join("data"), old_bytes).unwrap();
        fs::write(stage_dir.join("data/inner.bin"), new_bytes).unwrap();
        use sha1::Digest;
        let old_hash = format!("{:x}", sha1::Sha1::digest(old_bytes));
        let new_hash = format!("{:x}", sha1::Sha1::digest(new_bytes));
        let j = Journal::new(
            &target,
            &root,
            Some(&root),
            vec![
                Change {
                    path: PathBuf::from("data"),
                    existed: true,
                    original: Some((old_bytes.len() as u64, old_hash)),
                    incoming: None,
                },
                Change {
                    path: PathBuf::from("data/inner.bin"),
                    existed: false,
                    original: None,
                    incoming: Some((new_bytes.len() as u64, new_hash)),
                },
            ],
        );
        let reg = dir.path().join("reg");
        fs::create_dir_all(&reg).unwrap();
        let p = progress();
        assert!(j.execute(&reg, &p, |_| Err("rollback")).is_err());
        assert!(root.join("data").is_file());
        assert_eq!(fs::read(root.join("data")).unwrap(), old_bytes);
        assert!(stage_dir.join("data/inner.bin").is_file());
        j.execute(&reg, &p, |_| Ok(())).unwrap();
        assert_eq!(fs::read(root.join("data/inner.bin")).unwrap(), new_bytes);
    }

    fn stamp() -> Stamp {
        (3, "a9993e364706816aba3e25717850c26c9cd0d89d".into())
    }

    fn fixture(old: &[u8], original: Option<Stamp>) -> (tempfile::TempDir, Journal) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("game");
        let target = Target::Steam(7);
        let path = PathBuf::from("data/file.dat");
        let partial = stage(&dir, &target).unwrap();
        fs::create_dir_all(dir.join("data")).unwrap();
        fs::create_dir_all(partial.join("data")).unwrap();
        fs::write(dir.join(&path), old).unwrap();
        fs::write(partial.join(&path), b"abc").unwrap();
        let journal = Journal::new(
            &target,
            &dir,
            Some(&dir),
            vec![Change {
                path,
                existed: true,
                original,
                incoming: Some(stamp()),
            }],
        );
        (root, journal)
    }

    #[test]
    fn steam_journal_cannot_publish_or_recover_over_client_data() {
        let (root, mut journal) = fixture(b"old", None);
        journal.changes[0].path = "Steam/config/loginusers.vdf".into();
        assert!(journal.validate().is_err());
        journal.changes[0].path = "steamapps/appmanifest_42.acf".into();
        assert!(journal.validate().is_err());
        journal.changes[0].path = "data/file.dat".into();
        journal.changes[0].original = Some(stamp());
        journal.destination = Some(root.path().join("Steam/appcache"));
        assert!(journal.validate().is_err());
        let client = root.path().join("Steam/userdata");
        fs::create_dir_all(&client).unwrap();
        journal.destination = Some(client.clone());
        journal.source = client;
        let path = pending(root.path(), &journal.target);
        let operation = Pending {
            journal,
            ids: vec![],
        };
        write(&path, &serde_json::to_vec(&operation).unwrap(), false).unwrap();
        assert!(recover(root.path(), &path).is_err());
        assert!(path.is_file());
    }

    #[test]
    fn journal_rejects_epic_metadata_on_publish_move_and_recovery() {
        let (root, mut journal) = fixture(b"old", None);
        journal.target = Target::Epic("studio:item:game".into());
        assert!(journal.validate().is_ok());
        journal.changes[0].path = ".EGSTORE/manifest".into();
        assert!(journal.validate().is_err());
        journal.changes[0].path = "data/file.dat".into();
        journal.changes[0].original = Some(stamp());
        journal.destination = Some(root.path().join("Epic Games/Launcher/Binaries"));
        assert!(journal.validate().is_err());
        journal.destination = Some(root.path().join("Epic Games"));
        journal.changes[0].path = "Launcher/Portal/client.ini".into();
        assert!(journal.validate().is_err());
        journal.destination = Some(root.path().join("Epic Games/InstalledGame"));
        assert!(journal.validate().is_ok());
        journal.source = root.path().join("com.epicgames.eglv2/settings");
        fs::create_dir_all(&journal.source).unwrap();
        assert!(journal.validate().is_err());
    }

    #[test]
    fn binary_indexes_do_not_skip_verification_by_game_specific_name() {
        for name in ["_.index.bin", "_.index.high.bin", "_.index.low.bin", "engine.bin"] {
            assert!(!is_asset_container(Path::new(name), 1));
        }
        assert!(is_asset_container(Path::new("base.BUNDLE.Bin"), 1));
        assert!(!is_asset_container(Path::new("base.bundle.bin"), 0));
    }

    #[test]
    fn steam_patch_skips_only_unchanged_data_and_rechecks_identity_at_commit() {
        let root = tempfile::tempdir().unwrap();
        let rel = Path::new("base.pak");
        let archive = root.path().join(rel);
        fs::write(&archive, b"game").unwrap();
        fs::write(root.path().join("game.exe"), b"game").unwrap();
        let mut payload = Payload::default();
        let p = progress();
        let updated = std::time::SystemTime::now() + Duration::from_secs(2);
        let hash = "a".repeat(40);
        assert!(!payload.reuse_steam_data(root.path(), rel, 4, &hash, std::time::UNIX_EPOCH, &p).unwrap());
        assert!(!payload.reuse_steam_data(root.path(), rel, 5, &hash, updated, &p).unwrap());
        assert!(!payload.reuse_steam_data(root.path(), Path::new("game.exe"), 4, &hash, updated, &p).unwrap());
        assert!(payload.reuse_steam_data(root.path(), rel, 4, &hash, updated, &p).unwrap());
        let locks = payload.lock_reused(root.path(), &p).unwrap();
        assert!(locks.is_empty());
        assert_eq!(p.processed.load(Ordering::Relaxed), 0);
        drop(locks);
        fs::rename(&archive, root.path().join("old.pak")).unwrap();
        fs::write(&archive, b"swap").unwrap();
        assert!(payload.lock_reused(root.path(), &p).is_err());
        assert!(!payload.examine(rel, &archive, 4, &hash, &p).unwrap());
        assert!(payload.lock_reused(root.path(), &p).unwrap().is_empty());
    }

    #[test]
    fn large_unchanged_files_remain_readable_and_unlock_when_cancelled() {
        use sha1::{Digest, Sha1};
        let root = tempfile::tempdir().unwrap();
        let rel = Path::new("base.pak");
        let file = root.path().join(rel);
        let mut payload = Payload::default();
        let data = vec![42u8; KEEP_OPEN_SIZE as usize];
        let hash = format!("{:x}", Sha1::digest(&data));
        fs::write(&file, &data).unwrap();
        let p = progress();
        assert!(payload
            .examine(rel, &file, KEEP_OPEN_SIZE, &hash, &p)
            .unwrap());
        assert_eq!(payload.pinned.len(), 1);
        assert!(fs::write(&file, b"bad").is_err());
        assert_eq!(fs::read(&file).unwrap(), data);
        assert!(payload.lock_reused(root.path(), &p).is_ok());
        p.stop.store(true, Ordering::Release);
        assert!(payload.lock_reused(root.path(), &p).is_err());
        drop(payload);
        fs::write(file, b"ok").unwrap();
    }

    #[test]
    fn larger_archive_replaces_a_pin_and_evicted_contents_are_rechecked() {
        use sha1::{Digest, Sha1};
        let root = tempfile::tempdir().unwrap();
        let mut payload = Payload::default();
        let p = progress();
        for (name, size) in [("first", KEEP_OPEN_SIZE), ("larger", KEEP_OPEN_SIZE + 1)] {
            let path = root.path().join(name);
            let bytes = vec![42; size as usize];
            let stamp = (size, format!("{:x}", Sha1::digest(&bytes)));
            fs::write(&path, bytes).unwrap();
            let mut file = Locked::open(&path, None, false).unwrap();
            file.verify(&stamp, Some(&p)).unwrap();
            payload.inventory.insert(name.into(), stamp);
            payload.keep_verified(Path::new(name), file, 1);
        }
        assert_eq!(payload.pinned.len(), 1);
        assert!(fs::write(root.path().join("larger"), b"bad").is_err());
        let before = p.processed.load(Ordering::Relaxed);
        drop(payload.lock_reused(root.path(), &p).unwrap());
        assert_eq!(p.processed.load(Ordering::Relaxed) - before, KEEP_OPEN_SIZE);
        fs::write(root.path().join("first"), vec![1; KEEP_OPEN_SIZE as usize]).unwrap();
        assert!(payload.lock_reused(root.path(), &p).is_err());
    }

    #[test]
    fn unchanged_files_must_still_match_at_commit_and_stay_locked() {
        let root = tempfile::tempdir().unwrap();
        let rel = Path::new("base.pak");
        let file = root.path().join(rel);
        let mut payload = Payload::default();
        let p = progress();
        let hash = "a9993e364706816aba3e25717850c26c9cd0d89d";
        fs::write(&file, b"abc").unwrap();
        assert!(payload.examine(rel, &file, 3, hash, &p).unwrap());
        let locked = payload.lock_reused(root.path(), &p).unwrap();
        assert!(fs::write(&file, b"xyz").is_err());
        drop(locked);
        fs::write(&file, b"xyz").unwrap();
        assert!(payload.lock_reused(root.path(), &p).is_err());
        fs::remove_file(&file).unwrap();
        assert!(payload.lock_reused(root.path(), &p).is_err());
        assert!(!payload.examine(rel, &file, 3, hash, &p).unwrap());
        assert!(payload.lock_reused(root.path(), &p).unwrap().is_empty());
    }

    fn interrupt(root: &Path, journal: &Journal) -> PathBuf {
        let path = pending(root, &journal.target);
        let prepared = journal.prepare(&progress()).unwrap();
        write(
            &path,
            &serde_json::to_vec(&prepared.operation).unwrap(),
            false,
        )
        .unwrap();
        journal.apply(&progress(), &prepared).unwrap();
        path
    }

    fn publication(moving: bool) -> (tempfile::TempDir, Journal) {
        let (root, mut journal) = fixture(b"abc", Some(stamp()));
        if moving {
            let dir = root.path().join("destination");
            fs::create_dir(&dir).unwrap();
            fs::rename(
                stage(&journal.source, &journal.target).unwrap(),
                stage(&dir, &journal.target).unwrap(),
            )
            .unwrap();
            journal.destination = Some(dir);
        }
        (root, journal)
    }

    #[test]
    fn patch_local_application_accounts_only_for_outstanding_reads() {
        let (_root, journal) = publication(false);
        let mut payload = Payload::default();
        let p = progress();
        p.processed.store(55_000_000_000, Ordering::Relaxed);
        payload
            .inventory
            .insert("same.dat".into(), (17, "opaque".into()));
        payload.reused.insert("same.dat".into(), None);
        journal.measure_patch(&payload, &p);
        assert_eq!(p.apply_counts(), Some((0, 23)));
        let _prepared = journal.prepare(&p).unwrap();
        assert_eq!(p.processed.load(Ordering::Relaxed), 55_000_000_003);
    }

    #[test]
    fn patch_local_backup_verification_finishes_the_disk_plan_even_after_a_late_stop() {
        for moving in [false, true] {
            let (root, journal) = publication(moving);
            let p = progress();
            journal.measure_patch(&Payload::default(), &p);
            let expected = if moving { 9 } else { 6 };
            assert_eq!(p.apply_counts(), Some((0, expected)));
            journal
                .execute(root.path(), &p, |_| {
                    assert_eq!(p.processed.load(Ordering::Relaxed), expected - 3);
                    p.stop.store(true, Ordering::Release);
                    Ok(())
                })
                .unwrap();
            assert_eq!(p.processed.load(Ordering::Relaxed), expected);
            assert_eq!(p.transferred(), 0);
            assert!(p.backup_note.get().is_none());
            assert!(!journal.backup().unwrap().exists());
        }
    }

    #[test]
    fn large_move_keeps_verified_backup_locked_until_commit_or_rollback() {
        use sha1::{Digest, Sha1};
        let (root, mut journal) = publication(true);
        let data = vec![b'x'; KEEP_OPEN_SIZE as usize];
        let stamp = (KEEP_OPEN_SIZE, format!("{:x}", Sha1::digest(&data)));
        let rel = Path::new("data/file.dat");
        let live = journal.source.join(rel);
        let saved = journal.backup().unwrap().join(rel);
        let dir = journal.destination.as_ref().unwrap();
        let partial = stage(dir, &journal.target).unwrap().join(rel);
        fs::write(&live, &data).unwrap();
        fs::write(&partial, &data).unwrap();
        journal.changes[0].original = Some(stamp.clone());
        journal.changes[0].incoming = Some(stamp);

        assert_eq!(
            journal.execute(root.path(), &progress(), |_| {
                assert!(saved.exists() && fs::write(&saved, b"bad").is_err());
                Err("rollback")
            }),
            Err("rollback")
        );
        assert!(live.is_file() && partial.is_file());
        let p = progress();
        journal.measure_patch(&Payload::default(), &p);
        journal.execute(root.path(), &p, |_| Ok(())).unwrap();
        let read = 2 * KEEP_OPEN_SIZE; // Incoming and original, once each.
        assert_eq!(p.processed.load(Ordering::Relaxed), read);
        assert_eq!(p.apply_counts(), Some((read, read)));
        assert!(p.backup_note.get().is_none());
        assert!(!live.exists() && !journal.backup().unwrap().exists());
        assert!(!journal.source.join("data").exists());
        assert!(journal.source.is_dir());
        assert_eq!(fs::read(dir.join(rel)).unwrap(), data);
    }

    #[test]
    fn patch_local_changed_backup_reduces_the_plan_without_crediting_a_read() {
        let (root, journal) = fixture(b"changed", Some(stamp()));
        let p = progress();
        journal.measure_patch(&Payload::default(), &p);
        assert_eq!(p.apply_counts(), Some((0, 6)));
        journal.execute(root.path(), &p, |_| Ok(())).unwrap();
        assert_eq!(p.apply_counts(), Some((3, 3)));
        assert_eq!(p.processed.load(Ordering::Relaxed), 3);
        assert_eq!(p.transferred(), 0);
        assert_eq!(
            fs::read(journal.backup().unwrap().join("data/file.dat")).unwrap(),
            b"changed"
        );
    }

    #[test]
    fn patch_local_locked_file_must_still_match_the_published_path() {
        let (root, journal) = publication(false);
        let prepared = journal.prepare(&progress()).unwrap();
        let other = root.path().join("same-bytes");
        fs::write(&other, b"abc").unwrap();
        let locked = prepared.incoming[0].as_ref().unwrap();
        assert!(locked.confirms_path(&other).is_err());
    }

    #[test]
    fn prepared_update_reads_the_assembled_file_once_and_keeps_it_locked() {
        let (root, journal) = publication(false);
        let partial = stage(&journal.source, &journal.target)
            .unwrap()
            .join("data/file.dat");
        let live = journal.source.join("data/file.dat");
        let p = progress();
        let prepared = journal.prepare(&p).unwrap();
        assert_eq!(p.processed.load(Ordering::Relaxed), 3);
        assert!(fs::write(&partial, b"bad").is_err());
        assert!(fs::rename(&partial, root.path().join("other")).is_err());
        journal.apply(&p, &prepared).unwrap();
        assert!(fs::write(&live, b"bad").is_err());
        assert_eq!(p.processed.load(Ordering::Relaxed), 3);
        assert_eq!(p.scanning.load(Ordering::Relaxed), 0);
        assert_eq!(p.done.load(Ordering::Relaxed), 0);
        assert_eq!(p.transferred(), 0);
        drop(prepared.incoming);
        journal.rollback(&prepared.operation.ids).unwrap();
        assert_eq!(fs::read(partial).unwrap(), b"abc");
        assert_eq!(fs::read(live).unwrap(), b"abc");
    }

    #[test]
    fn corrupted_stage_never_replaces_the_original() {
        for moving in [true, false] {
            for bad in [b"bad".as_slice(), b"x"] {
                let (root, journal) = publication(moving);
                let dir = journal.destination.as_ref().unwrap();
                let partial = stage(dir, &journal.target).unwrap().join("data/file.dat");
                fs::write(&partial, bad).unwrap();
                let p = progress();
                let result = journal.execute(root.path(), &p, |_| panic!("unexpected commit"));
                assert!(result.is_err());
                assert!(!p.staging.load(Ordering::Acquire));
                assert_eq!(
                    fs::read(journal.source.join("data/file.dat")).unwrap(),
                    b"abc"
                );
                assert_eq!(fs::read(&partial).unwrap(), bad);
                if moving {
                    assert!(!dir.join("data/file.dat").exists());
                }
                assert!(!journal.backup().unwrap().exists());
                assert!(!pending(root.path(), &journal.target).exists());
            }
        }
    }

    #[test]
    fn incoming_contents_are_locked_until_commit_then_released() {
        for moving in [true, false] {
            let (root, journal) = publication(moving);
            let dst = journal.destination.as_ref().unwrap().join("data/file.dat");
            let p = progress();
            journal
                .execute(root.path(), &p, |_| {
                    assert!(fs::write(&dst, b"bad").is_err());
                    Ok(())
                })
                .unwrap();
            assert!(p.backup_note.get().is_none());
            assert_eq!(fs::read(&dst).unwrap(), b"abc");
            fs::write(dst, b"ok!").unwrap();
        }
    }

    #[test]
    fn changed_destination_keeps_the_last_good_copy_after_commit() {
        for moving in [true, false] {
            let (root, journal) = publication(moving);
            let dst = journal.destination.as_ref().unwrap().join("data/file.dat");
            let path = interrupt(root.path(), &journal);
            let pending: Pending<Journal> = read(&path).unwrap();
            fs::write(&dst, b"bad").unwrap();
            assert!(journal.finish(&pending.ids, None).unwrap());
            assert_eq!(fs::read(&dst).unwrap(), b"bad");
            assert_eq!(
                fs::read(journal.backup().unwrap().join("data/file.dat")).unwrap(),
                b"abc"
            );
        }
    }

    #[test]
    fn rollback_refuses_same_bytes_in_a_different_file() {
        for moving in [true, false] {
            let (root, journal) = publication(moving);
            let path = interrupt(root.path(), &journal);
            let dst = journal.destination.as_ref().unwrap().join("data/file.dat");
            let original = root.path().join("displaced");
            fs::rename(&dst, &original).unwrap();
            fs::write(&dst, b"abc").unwrap();
            assert!(recover(root.path(), &path).is_err());
            assert!(path.exists());
            assert_eq!(fs::read(&dst).unwrap(), b"abc");
            assert_eq!(fs::read(original).unwrap(), b"abc");
            assert_eq!(
                fs::read(journal.backup().unwrap().join("data/file.dat")).unwrap(),
                b"abc"
            );
        }
    }

    #[test]
    fn rollback_never_overwrites_a_new_source_or_partial() {
        for moving in [true, false] {
            let (root, journal) = publication(moving);
            let path = interrupt(root.path(), &journal);
            let conflict = if moving {
                journal.source.clone()
            } else {
                stage(&journal.source, &journal.target).unwrap()
            }
            .join("data/file.dat");
            fs::write(&conflict, b"foreign").unwrap();
            assert!(recover(root.path(), &path).is_err());
            assert!(path.exists());
            assert_eq!(fs::read(conflict).unwrap(), b"foreign");
            assert_eq!(
                fs::read(journal.backup().unwrap().join("data/file.dat")).unwrap(),
                b"abc"
            );
        }
    }

    #[test]
    fn cleanup_preserves_a_replaced_backup_even_if_its_contents_match() {
        let (root, journal) = publication(false);
        let backup = journal.backup().unwrap().join("data/file.dat");
        let p = progress();
        journal
            .execute(root.path(), &p, |_| {
                fs::rename(&backup, root.path().join("displaced")).unwrap();
                fs::write(&backup, b"abc").unwrap();
                Ok(())
            })
            .unwrap();
        assert!(p
            .backup_note
            .get()
            .unwrap()
            .contains(&journal.backup_name()));
        assert_eq!(fs::read(backup).unwrap(), b"abc");
    }

    #[test]
    fn update_keeps_imported_and_modified_files_only() {
        for (old, original, keep) in [
            (b"abc".as_slice(), Some(stamp()), false),
            (b"mod".as_slice(), Some(stamp()), true),
            (b"configuration".as_slice(), None, true),
        ] {
            let (root, journal) = fixture(old, original);
            let p = progress();
            journal.execute(root.path(), &p, |_| Ok(())).unwrap();
            assert_eq!(
                fs::read(journal.source.join("data/file.dat")).unwrap(),
                b"abc"
            );
            let saved = journal.backup().unwrap().join("data/file.dat");
            assert_eq!(saved.exists(), keep);
            let message = p.completion("Игра", "Установлено");
            if keep {
                assert!(message.ends_with(&journal.backup_name()));
                assert_eq!(fs::read(saved).unwrap(), old);
            } else {
                assert_eq!(message, "Игра · Установлено");
            }
            assert!(!pending(root.path(), &journal.target).exists());
        }
    }

    #[test]
    fn rechecking_an_import_keeps_the_first_backup_without_repeating_the_notice() {
        let (root, import) = fixture(b"custom", None);
        let first = progress();
        import.execute(root.path(), &first, |_| Ok(())).unwrap();
        let rel = Path::new("data/file.dat");
        let saved = import.backup().unwrap().join(rel);
        assert!(first
            .completion("Игра", "Установлено")
            .ends_with(&import.backup_name()));

        let p = progress();
        let mut payload = Payload::default();
        let (len, hash) = stamp();
        let dir = &import.source;
        assert!(payload
            .examine(rel, &dir.join(rel), len, &hash, &p)
            .unwrap());
        let check = Journal::new(&import.target, dir, Some(dir), Vec::new());
        check
            .execute(root.path(), &p, |_| {
                let _guard = payload.lock_reused(dir, &p)?;
                Ok(())
            })
            .unwrap();
        assert_eq!(p.completion("Игра", "Установлено"), "Игра · Установлено");
        assert!(!check.backup().unwrap().exists());
        assert_eq!(fs::read(saved).unwrap(), b"custom");
    }

    fn write_marker(root: &Path, journal: &Journal) -> PathBuf {
        let marker = Record {
            title: String::new(),
            target: journal.target.clone(),
            directory: journal.destination.clone().unwrap_or_else(|| journal.source.clone()),
            entry: Entry { exe: "game.exe".into(), ..Default::default() },
            version: "2".into(),
            bytes: 3,
            index: String::new(),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: journal.destination.is_none(),
            retained_exe: None,
            transaction: journal.id.clone(),
        };
        let record_path = root.join("steam-7.json");
        write(&record_path, &serde_json::to_vec(&marker).unwrap(), true).unwrap();
        record_path
    }

    #[test]
    fn interrupted_removal_replays_only_same_files_of_the_same_removed_copy() {
        for state in ["uncommitted", "committed", "reinstalled", "overlap"] {
            let (root, mut journal) = fixture(b"abc", Some(stamp()));
            journal.destination = None;
            journal.changes[0].incoming = None;
            let mut plan = removal::Plan::default();
            let time = std::time::SystemTime::now() + Duration::from_secs(2);
            // Snapshot enumerates the directory once. Install the entire
            // fixture before the first lookup, just like a completed game.
            let names = ["clean.pak", "gone.pak", "changed.pak", "replaced.pak"];
            for name in names {
                fs::write(journal.source.join(name), b"abc").unwrap();
            }
            for name in names {
                assert!(plan.defer(&journal.source, Path::new(name), 3, time));
            }
            let journal = journal.with_removal(plan);
            let path = interrupt(root.path(), &journal);
            let game = &journal.source;
            if state != "uncommitted" {
                let marker = write_marker(root.path(), &journal);
                if state == "overlap" {
                    let mut other: Record = read(&marker).unwrap();
                    other.removed = false;
                    other.target = Target::Steam(8);
                    fs::write(root.path().join("steam-8.json"), other.encoded().unwrap()).unwrap();
                }
                if state == "reinstalled" {
                    fs::write(game.join("game.exe"), b"new").unwrap();
                }
                // Crash halfway through cleanup. A later name can refer to a
                // different file, even one containing the very same bytes.
                fs::remove_file(game.join("gone.pak")).unwrap();
                fs::rename(game.join("replaced.pak"), game.join("moved")).unwrap();
                fs::write(game.join("replaced.pak"), b"abc").unwrap();
                fs::write(game.join("changed.pak"), b"modified").unwrap();
            }
            recover(root.path(), &path).unwrap();
            assert_eq!(game.join("clean.pak").exists(), state != "committed");
            assert_eq!(game.join("data/file.dat").exists(), state == "uncommitted");
            assert!(game.join("changed.pak").is_file() && game.join("replaced.pak").is_file());
            assert!(!path.exists());
        }
    }

    #[test]
    fn committed_recovery_preserves_backups_for_damaged_or_missing_files() {
        for legacy in [true, false] {
            for missing in [true, false] {
                let (root, journal) = publication(true);
                let path = interrupt(root.path(), &journal);
                if legacy {
                    write(&path, &serde_json::to_vec(&journal).unwrap(), true).unwrap();
                }
                write_marker(root.path(), &journal);
                let live = journal.destination.as_ref().unwrap().join("data/file.dat");
                if missing {
                    fs::remove_file(&live).unwrap();
                } else {
                    fs::write(&live, b"bad").unwrap();
                }
                recover(root.path(), &path).unwrap();
                let backup = journal.backup().unwrap().join("data/file.dat");
                assert_eq!(fs::read(backup).unwrap(), b"abc");
                assert!(!path.exists());
            }
        }
    }

    #[test]
    fn interrupted_publish_rolls_back_until_commit_marker_is_durable() {
        let (root, journal) = fixture(b"old", None);
        let path = interrupt(root.path(), &journal);
        recover(root.path(), &path).unwrap();
        assert_eq!(
            fs::read(journal.source.join("data/file.dat")).unwrap(),
            b"old"
        );
        let partial = stage(&journal.source, &journal.target)
            .unwrap()
            .join("data/file.dat");
        assert_eq!(fs::read(&partial).unwrap(), b"abc");
        let path = interrupt(root.path(), &journal);
        let record_path = write_marker(root.path(), &journal);
        // A late import cannot replace the completed installation record.
        assert!(write(&record_path, b"stale", false).is_err());
        recover(root.path(), &path).unwrap();
        assert_eq!(
            fs::read(journal.source.join("data/file.dat")).unwrap(),
            b"abc"
        );
        assert_eq!(
            fs::read(journal.backup().unwrap().join("data/file.dat")).unwrap(),
            b"old"
        );
        assert!(!path.exists());
        assert!(!partial.exists());
    }

    #[test]
    fn recovery_never_overwrites_a_new_user_file() {
        let (root, journal) = fixture(b"old", None);
        let path = interrupt(root.path(), &journal);
        let live = journal.source.join("data/file.dat");
        fs::write(&live, b"local changes after interruption").unwrap();
        assert!(recover(root.path(), &path).is_err());
        assert!(path.exists());
        assert_eq!(fs::read(live).unwrap(), b"local changes after interruption");
        assert_eq!(
            fs::read(journal.backup().unwrap().join("data/file.dat")).unwrap(),
            b"old"
        );
    }

    #[test]
    fn interrupted_remove_recovers_original_paths() {
        let (root, mut journal) = fixture(b"abc", Some(stamp()));
        journal.destination = None;
        journal.changes[0].incoming = None;
        let path = interrupt(root.path(), &journal);
        let original = journal.source.join("data/file.dat");
        assert!(!original.exists());
        recover(root.path(), &path).unwrap();
        assert_eq!(fs::read(original).unwrap(), b"abc");
        assert!(!path.exists());
    }

    #[test]
    fn expired_dlc_grant_during_publish_rolls_back_before_receipt() {
        let (root, journal) = fixture(b"before", None);
        let mut queue = crate::install::grants::tests::queue();
        queue.jobs[0].row.target = journal.target.clone();
        let meter = queue.active_steam.clone().unwrap();
        meter.select_dlc(&[(19, 20)]).unwrap();
        let live = journal.source.join("data/file.dat");
        let result = journal.execute(root.path(), &meter, |_| {
            assert_eq!(fs::read(&live).unwrap(), b"abc");
            queue.licenses_changing(7);
            assert!(queue.recheck_steam(7, |_| Some(Vec::new())));
            meter.confirm_access()
        });
        assert_eq!(result, Err(crate::install::STOP));
        assert_eq!(fs::read(&live).unwrap(), b"before");
        let partial = stage(&journal.source, &journal.target)
            .unwrap()
            .join("data/file.dat");
        assert_eq!(fs::read(partial).unwrap(), b"abc");
        assert!(!pending(root.path(), &journal.target).exists());
    }

    #[test]
    fn failed_commit_restores_the_original_and_staged_files() {
        let (root, journal) = fixture(b"before", None);
        let result = journal.execute(root.path(), &progress(), |_| Err("commit failed"));
        assert_eq!(result, Err("commit failed"));
        assert_eq!(
            fs::read(journal.source.join("data/file.dat")).unwrap(),
            b"before"
        );
        let partial = stage(&journal.source, &journal.target)
            .unwrap()
            .join("data/file.dat");
        assert_eq!(fs::read(partial).unwrap(), b"abc");
        assert!(!pending(root.path(), &journal.target).exists());
    }
}
