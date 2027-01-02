//! Remove only published inventory entries. Deferred assets use directory
//! metadata. Other candidates need a content check before entering the journal.
//! Persist only exact identities, never a list of names to delete on restart.
use super::*;

// Recovery may delete deferred files only if an absent or retained launcher
// still agrees with the tombstone. An inaccessible path is not a missing file.
pub(super) fn still_removed(record: &Record) -> bool {
    let Ok(path) = record.entry.validate().and_then(|rel| checked(&record.directory, &rel)) else {
        return false;
    };
    match fs::symlink_metadata(path) {
        Ok(meta) => meta.is_file()
            && record.retained_exe == Some((meta.len(), meta.last_write_time())),
        Err(e) => e.kind() == ErrorKind::NotFound && record.retained_exe.is_none(),
    }
}

#[derive(Serialize, Deserialize)]
struct Original {
    rel: PathBuf,
    id: FileId,
    times: FileTimes,
    size: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(in crate::install) struct Plan {
    #[serde(skip)]
    snapshot: steam_files::Snapshot,
    originals: Vec<Original>,
    #[serde(skip)]
    shared: usize,
}

impl Plan {
    pub(super) fn into_journal(mut self) -> Self {
        self.snapshot = steam_files::Snapshot::default();
        self
    }

    pub(super) fn is_empty(&self) -> bool {
        self.originals.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.originals.len()
    }

    pub(super) fn validate(&self, root: &Path, steam: &steam_protection::Guard) -> Result<()> {
        for item in &self.originals {
            let path = &item.rel;
            if relative(path.to_str().ok_or(PATH_ERROR)?)? != *path
                || storage::save_path(path)
                || !is_asset_container(path, item.size)
                || item.times.0.iter().any(|&t| t <= 0)
            {
                return Err(PATH_ERROR);
            }
            epic::check_change(root, None, path)?;
            steam.check_change(path)?;
        }
        Ok(())
    }

    // The reversible path also preserves shared files. Test the same handle
    // we hash. Locked::open rechecks link count before any journaled rename.
    pub(in crate::install) fn verify_candidate(
        &mut self,
        path: &Path,
        size: u64,
        hash: &str,
        p: &Progress,
    ) -> Result<bool> {
        if !path.is_file() {
            return Ok(false);
        }
        let mut file = fs::File::options()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| DISK_ERROR)?;
        let info = file_info(&file).map_err(|_| DISK_ERROR)?;
        if info.nNumberOfLinks != 1 {
            self.shared += 1;
            return Ok(false);
        }
        let len = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
        if len != size {
            return Ok(false);
        }
        matches_contents(&mut file, hash, Some(p))
    }

    pub(in crate::install) fn defer(
        &mut self,
        root: &Path,
        rel: &Path,
        size: u64,
        published: std::time::SystemTime,
    ) -> bool {
        // A newer depot can advance LastUpdated after a same-size edit
        // to an older config. Never trust that timestamp for user data.
        if !is_asset_container(rel, size) {
            return false;
        }
        let Some((id, times)) = self.snapshot.take(root, rel, size) else {
            return false;
        };
        // Creation, last write and NTFS change time must all predate publication.
        // Reading a file or playing a game does not advance these timestamps.
        if !times.precedes(published) {
            return false;
        }
        self.originals.push(Original {
            rel: rel.to_owned(),
            id,
            times,
            size,
        });
        true
    }

    pub(super) fn discard(&self, root: &Path, progress: Option<&Progress>) {
        let originals = &self.originals;
        if originals.is_empty() && self.shared == 0 {
            return;
        }
        // Keep the publication lock until all handles are closed. There is no
        // directory-wide delete, even for an apparently empty installation.
        let stride = originals.len().div_ceil(4).max(256);
        let retained = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            let mut retained = self.shared;
            for batch in originals.chunks(stride) {
                let cleanup = move || {
                    let mut held = None;
                    let mut retained = 0;
                    for item in batch {
                        let parent = item.rel.parent();
                        if held.as_ref().map(|(path, _)| *path) != parent {
                            held = parent.and_then(|path| {
                                pin_directory(root, path).ok().map(|guard| (path, guard))
                            });
                        }
                        if held.is_none() || item.remove(root).is_err() {
                            retained += 1;
                        }
                        if let Some(p) = progress {
                            p.removal_advanced();
                        }
                    }
                    retained
                };
                match std::thread::Builder::new().spawn_scoped(scope, cleanup) {
                    Ok(worker) => workers.push((worker, batch.len())),
                    Err(_) => retained += cleanup(),
                }
            }
            for (worker, len) in workers {
                retained += worker.join().unwrap_or(len);
            }
            retained
        });
        if let Some(p) = progress.filter(|_| retained != 0) {
            let _ = p.backup_note.set(format!(
                "Изменённые, занятые или общие файлы оставлены на диске · {retained}"
            ));
        }
        prune(root, originals.iter().map(|item| item.rel.as_path()));
    }
}

// Prune only ancestors of participating files, deepest first. The installation
// root must survive until the pending journal has been removed.
pub(super) fn prune<'a>(root: &Path, paths: impl IntoIterator<Item = &'a Path>) {
    let mut parents = std::collections::BTreeSet::new();
    for path in paths {
        for dir in path.ancestors().skip(1) {
            if dir.as_os_str().is_empty() || !parents.insert(dir) {
                break;
            }
        }
    }
    for rel in parents.into_iter().rev() {
        if let Some(ancestor) = rel.parent() {
            if let Ok(_guard) = pin_directory(root, ancestor) {
                if let Ok(path) = checked(root, rel) {
                    let _ = fs::remove_dir(path);
                }
            }
        }
    }
}

// Hold ordinary directory handles without FILE_SHARE_DELETE so the path
// cannot be switched to a junction while a worker is deleting its entries.
fn pin_directory(root: &Path, parent: &Path) -> Result<Vec<fs::File>> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_READ_ATTRIBUTES, FILE_SHARE_WRITE,
    };
    let path = root.join(parent);
    let mut held = Vec::new();
    for dir in path
        .ancestors()
        .filter(|d| d.file_name().is_some())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let handle = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)
            .map_err(|_| DISK_ERROR)?;
        let attrs = handle.metadata().map_err(|_| DISK_ERROR)?.file_attributes();
        if attrs & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
            != FILE_ATTRIBUTE_DIRECTORY
        {
            return Err(PATH_ERROR);
        }
        held.push(handle);
    }
    Ok(held)
}

impl Original {
    fn remove(&self, root: &Path) -> Result<()> {
        // This same handle rejects reparse points, directories and multiple
        // links, denies writers, and is used both for identity and deletion.
        // This path uses metadata only. Don't ask Windows to open a large
        // container for data reads when marking it for deletion.
        use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
        let file = Locked::open_with_access(
            &root.join(&self.rel),
            Some(self.id),
            FILE_READ_ATTRIBUTES | DELETE | FILE_WRITE_ATTRIBUTES,
        )?;
        if file.len != self.size || FileTimes::read(&file.file) != Some(self.times) {
            return Err(RECOVERY);
        }
        file.discard()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(rel: PathBuf, index: u32) -> Original {
        Original {
            rel,
            id: [0xabcdef01, 12345678, index],
            times: FileTimes([134_433_216_000_000_000; 3]),
            size: 123_456_789,
        }
    }

    #[test]
    fn deferred_journal_rejects_non_assets_user_data_and_unsafe_paths() {
        let dir = tempfile::tempdir().unwrap();
        let guard = steam_protection::Guard::new(dir.path(), None).unwrap();
        for path in ["../other.pak", "game.exe", "Saved/slot.pak", ".egstore/client.pak"] {
            let mut plan = Plan::default();
            plan.originals.push(asset(path.into(), 42));
            assert!(plan.validate(dir.path(), &guard).is_err());
        }
    }

    #[test]
    fn deferred_journal_round_trips_65536_file_identities() {
        let mut plan = Plan::default();
        for i in 0..65_536 {
            let rel = format!(r"Content\Paks\{:04}\archive_0000000000_{i:08}.pak", i / 256);
            plan.originals.push(asset(rel.into(), i));
        }
        let journal = Journal::new(&Target::Steam(7), Path::new(r"D:\Game"), None, vec![])
            .with_removal(plan);
        let bytes = serde_json::to_vec(&Pending { journal, ids: vec![] }).unwrap();
        println!("Deferred journal for 65536 assets: {} bytes", bytes.len());
        assert!(bytes.len() < 16 * 1024 * 1024);
        let decoded: Pending<Journal> = serde_json::from_slice(&bytes).unwrap();
        let originals = decoded.journal.deferred.originals;
        assert_eq!(originals.len(), 65_536);
        assert_eq!(originals.last().unwrap().id[2], 65_535);
    }
}
