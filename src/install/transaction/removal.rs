//! Remove only published inventory entries. Deferred assets use directory
//! metadata. Other candidates need a content check before entering the journal.
//! Never replay an interrupted deletion against a future installation.
use super::*;

struct Original {
    rel: PathBuf,
    id: FileId,
    times: FileTimes,
    size: u64,
}

#[derive(Default)]
pub(in crate::install) struct Plan {
    snapshot: steam_files::Snapshot,
    originals: Vec<Original>,
    shared: usize,
}

impl Plan {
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

    pub(in crate::install) fn discard(self, root: &Path, p: &Progress) {
        let Self {
            originals,
            snapshot,
            shared,
        } = self;
        drop(snapshot);
        if originals.is_empty() && shared == 0 {
            return;
        }
        // Keep the publication lock until all handles are closed. There is no
        // directory-wide delete, even for an apparently empty installation.
        let stride = originals.len().div_ceil(4).max(256);
        let retained = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            let mut retained = shared;
            for batch in originals.chunks(stride) {
                let cleanup = move || {
                    let mut held = None;
                    batch
                        .iter()
                        .filter(|item| {
                            let Some(parent) = item.rel.parent() else {
                                return true;
                            };
                            if !matches!(&held, Some((path, _)) if path == parent) {
                                let Ok(guard) = pin_directory(root, parent) else {
                                    return true;
                                };
                                held = Some((parent.to_owned(), guard));
                            }
                            item.remove(root).is_err()
                        })
                        .count()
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
        if retained != 0 {
            let _ = p.backup_note.set(format!(
                "Изменённые, занятые или общие файлы оставлены на диске · {retained}"
            ));
        }
        let mut parents = std::collections::BTreeSet::new();
        for item in &originals {
            for dir in item.rel.ancestors().skip(1) {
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
        let file = Locked::open(&root.join(&self.rel), Some(self.id), true)?;
        if file.len != self.size || FileTimes::read(&file.file) != Some(self.times) {
            return Err(RECOVERY);
        }
        file.discard()
    }
}
