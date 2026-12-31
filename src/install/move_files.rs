use super::*;
use std::{
    collections::HashMap,
    ops::{Deref, DerefMut},
    sync::Mutex,
};

// The staging directory can already contain an interrupted installation.
// Only files created by this move are eligible for cancellation, even when
// another file at the same path has the expected contents.
#[derive(Clone, Default)]
pub(super) struct MoveFiles(Arc<Mutex<HashMap<PathBuf, Stamp>>>);

#[derive(PartialEq, Eq)]
struct Stamp {
    id: [u32; 3],
    size: u64,
    times: transaction::FileTimes,
}

impl Stamp {
    fn read(file: &fs::File) -> Option<Self> {
        let info = file_info(file).ok()?;
        if info.nNumberOfLinks != 1 || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0) {
            return None;
        }
        Some(Self {
            id: [
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            ],
            size: (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
            times: transaction::FileTimes::read(file)?,
        })
    }

    fn discard(&self, path: &Path) -> Result<()> {
        let file = partial_attributes(path, true)?;
        if Self::read(&file).as_ref() != Some(self) {
            return Err(PATH_ERROR);
        }
        discard_open(&file)
    }
}

pub(super) struct Output<'a> {
    file: fs::File,
    // Rust drops fields in declaration order. Windows finalizes write times
    // on close, so capture the final stamp after closing the writer.
    _claim: Claim<'a>,
}

struct Claim<'a> {
    files: &'a MoveFiles,
    path: &'a Path,
    id: [u32; 3],
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        let Ok(file) = partial_attributes(self.path, false) else {
            return;
        };
        if let Some(stamp) = Stamp::read(&file).filter(|s| s.id == self.id) {
            self.files
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(self.path.to_owned(), stamp);
        }
    }
}

impl Deref for Output<'_> {
    type Target = fs::File;
    fn deref(&self) -> &Self::Target {
        &self.file
    }
}

impl DerefMut for Output<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.file
    }
}

impl Progress {
    pub(super) fn create_move_file<'a>(&'a self, path: &'a Path) -> Result<Output<'a>> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let file = fs::File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .open(path)
            .map_err(|_| DISK_ERROR)?;
        let info = file_info(&file).map_err(|_| DISK_ERROR)?;
        Ok(Output {
            file,
            _claim: Claim {
                files: &self.move_files,
                path,
                id: [
                    info.dwVolumeSerialNumber,
                    info.nFileIndexHigh,
                    info.nFileIndexLow,
                ],
            },
        })
    }

    pub(super) fn discard_move_file(&self, path: &Path) -> Result<()> {
        let mut files = self.move_files.0.lock().unwrap_or_else(|e| e.into_inner());
        files
            .get(path)
            .ok_or("В папке переноса уже есть другой файл")?
            .discard(path)?;
        files.remove(path);
        Ok(())
    }
}

impl MoveFiles {
    pub(super) fn cleanup(&self, registry: &Path, root: &Path, target: &Target) -> Result<()> {
        let mut files = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if files.is_empty() {
            return Ok(());
        }
        transaction::ready_at(registry, target)?;
        let dest = root.join(key(target));
        storage::check_root(&dest)?;
        let stage = transaction::stage(&dest, target)?;
        for (path, stamp) in files.drain() {
            let Ok(rel) = path.strip_prefix(&stage) else {
                continue;
            };
            if checked(&stage, rel).as_ref() != Ok(&path) || stamp.discard(&path).is_err() {
                continue;
            }
            for parent in path.ancestors().skip(1) {
                if !parent.starts_with(&stage) || fs::remove_dir(parent).is_err() {
                    break;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(p: &Progress, path: &Path) {
        p.create_move_file(path)
            .unwrap()
            .write_all(b"game")
            .unwrap();
    }

    #[test]
    fn move_pause_keeps_copies_and_cancel_only_discards_owned_destination_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("destination");
        let target = Target::Steam(42);
        let destination = root.join(key(&target));
        let stage = transaction::stage(&destination, &target).unwrap();
        let source = tmp.path().join("source");
        let original = transaction::stage(&source, &target).unwrap().join("game");
        fs::create_dir_all(original.parent().unwrap()).unwrap();
        fs::write(&original, b"source").unwrap();
        fs::create_dir_all(stage.join("sub")).unwrap();
        let p = super::super::tests::progress();
        let own = stage.join("sub/game");
        let other = stage.join("other");
        let edited = stage.join("edited");
        let shared = stage.join("shared");
        let replaced = stage.join("replaced");
        fs::write(&other, b"game").unwrap();
        assert!(p.discard_move_file(&other).is_err());
        assert!(p.create_move_file(&other).is_err());
        for path in [&own, &edited, &shared, &replaced] {
            copy(&p, path);
        }
        let mut q = Queue::default();
        q.preview_running(Transfer::pending(target.clone(), "Game".into(), None));
        let mut job = q.jobs.remove(0);
        q.running = false;
        job.dir = source;
        job.operation = Operation::Move {
            root: root.clone(),
            record: [0; 32],
        };
        job.move_files = p.move_files.clone();
        q.interrupted(job, &p, STOP, &mut String::new());
        assert_eq!(q.jobs[0].row.phase, Phase::Paused);
        assert!(own.exists());
        fs::write(&edited, b"modified").unwrap();
        fs::hard_link(&shared, tmp.path().join("link")).unwrap();
        fs::rename(&replaced, tmp.path().join("prior")).unwrap();
        fs::write(&replaced, b"game").unwrap();
        let registry = tmp.path().join("registry");
        q.jobs[0]
            .move_files
            .cleanup(&registry, &root, &target)
            .unwrap();
        assert!(!own.exists());
        assert!(!stage.join("sub").exists());
        assert_eq!(fs::read(original).unwrap(), b"source");
        assert_eq!(fs::read(edited).unwrap(), b"modified");
        for path in [other, shared, replaced] {
            assert_eq!(fs::read(path).unwrap(), b"game");
        }
    }

    #[test]
    fn cancelled_move_respects_pending_transaction_and_destination_boundary() {
        let tmp = tempfile::tempdir().unwrap();
        let target = Target::Epic("studio:base:artifact".into());
        let root = tmp.path().join("games");
        let dest = root.join(key(&target));
        let stage = transaction::stage(&dest, &target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        let p = super::super::tests::progress();
        let own = stage.join("game");
        let outside = dest.join("user");
        copy(&p, &own);
        copy(&p, &outside);
        let pending = tmp.path().join(format!("{}.txn", key(&target)));
        fs::write(&pending, b"pending").unwrap();
        assert!(p.move_files.cleanup(tmp.path(), &root, &target).is_err());
        assert!(own.exists());
        fs::remove_file(pending).unwrap();
        p.move_files.cleanup(tmp.path(), &root, &target).unwrap();
        assert!(!stage.exists());
        assert!(outside.exists());
    }
}
