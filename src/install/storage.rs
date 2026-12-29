use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(super) type Inventory = BTreeMap<PathBuf, (u64, String)>;
const CHECK: &str = "Сначала выберите «Проверить файлы» в меню игры";
const OCCUPIED: &str = "В папке назначения уже есть файлы игры";
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Operation {
    Install,
    Move(PathBuf),
    Remove,
}
impl Operation {
    pub(super) fn completed(&self) -> &'static str {
        match self {
            Self::Install => "Установлено",
            Self::Move(_) => "Перенесено",
            Self::Remove => "Удалено",
        }
    }
}

pub(super) fn check_root(dir: &Path) -> Result<()> {
    use std::path::Prefix;
    let Some(Component::Prefix(prefix)) = dir.components().next() else {
        return Err(PATH_ERROR);
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(PATH_ERROR);
    };
    let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
    if !dir.is_absolute()
        || dir.file_name().is_none()
        || dir.components().any(|c| match c {
            Component::ParentDir => true,
            Component::Normal(name) => name.to_str().is_none_or(|s| {
                s.ends_with(['.', ' ']) || s.contains([':', '"', '<', '>', '|', '*', '?', '\0'])
            }),
            _ => false,
        })
        || !matches!(
            unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(drive.as_ptr()) },
            2 | 3
        )
    {
        return Err(PATH_ERROR);
    }
    for parent in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match fs::symlink_metadata(parent) {
            Ok(m) if m.file_attributes() & 0x400 != 0 || !m.is_dir() => return Err(PATH_ERROR),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(DISK_ERROR),
            _ => {}
        }
    }
    Ok(())
}
fn digest(target: &Target, dir: &Path, version: &str, data: &[u8]) -> Result<String> {
    let mut sha = Sha256::new();
    sha.update(serde_json::to_vec(&(target, dir, version)).map_err(|_| PATH_ERROR)?);
    sha.update(data);
    Ok(sha.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
pub(super) fn write_index(
    target: &Target,
    dir: &Path,
    version: &str,
    inventory: &Inventory,
) -> Result<String> {
    if inventory.is_empty() || key(target).is_empty() {
        return Err(CHECK);
    }
    let data = serde_json::to_vec(inventory).map_err(|_| PATH_ERROR)?;
    let index = digest(target, dir, version, &data)?;
    let path = registry().join(format!("{index}.index"));
    transaction::write(&path, &data, true)?;
    Ok(index)
}
pub(super) fn index_path(record: &Record) -> Result<PathBuf> {
    if record.index.len() != 64 || !record.index.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(CHECK);
    }
    Ok(registry().join(format!("{}.index", record.index)))
}
pub(super) fn read_index(record: &Record) -> Result<Inventory> {
    let path = index_path(record)?;
    checked(&registry(), Path::new(path.file_name().ok_or(CHECK)?))?;
    let data = fs::read(path).map_err(|_| CHECK)?;
    if digest(&record.target, &record.directory, &record.version, &data)? != record.index {
        return Err(CHECK);
    }
    serde_json::from_slice(&data).map_err(|_| CHECK)
}

// Delta between two inventories for the same DASH-managed directory. Files
// added or modified by the player are deliberately outside the removal set.
pub(super) fn retired(
    dir: &Path,
    previous: &Inventory,
    current: &Inventory,
    progress: &Progress,
) -> Result<Vec<transaction::Change>> {
    let windows_key = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    let retained = current
        .keys()
        .map(|path| windows_key(path))
        .collect::<std::collections::HashSet<_>>();
    if retained.is_empty() {
        return Err(CHECK);
    }
    let mut candidates = Vec::new();
    let mut bytes = 0u64;
    for (path, (size, hash)) in previous {
        progress.check()?;
        if retained.contains(&windows_key(path)) {
            continue;
        }
        let path = relative(path.to_str().ok_or(PATH_ERROR)?)?;
        // Check eligibility now, revalidate before moving, then verify the
        // backup before discarding it. Each pass reads the original once.
        let planned = size.checked_mul(3).ok_or(PATH_ERROR)?;
        bytes = bytes.checked_add(planned).ok_or(PATH_ERROR)?;
        candidates.push((path, *size, hash, planned));
    }
    let mut changes = Vec::new();
    if candidates.is_empty() {
        return Ok(changes);
    }
    let total = progress.reserve_apply_reads(bytes)?;
    for (path, size, hash, planned) in candidates {
        progress.check()?;
        let before = progress.processed.load(Ordering::Relaxed);
        match checked(dir, &path).and_then(|file| valid_file(&file, size, hash, progress)) {
            Ok(true) => changes.push(transaction::Change {
                path,
                existed: true,
                original: Some((size, hash.clone())),
                incoming: None,
            }),
            Err(STOP) => return Err(STOP),
            _ => {
                // Preserve modified files. Retain only the bytes actually
                // read, including a partial read before an I/O failure.
                let read = progress
                    .processed
                    .load(Ordering::Relaxed)
                    .saturating_sub(before);
                total.fetch_sub(planned.saturating_sub(read), Ordering::Relaxed);
            }
        }
    }
    Ok(changes)
}

// Only move verified files. A failed copy never removes the original.
// Saves, mods and modified files stay in the original directory.
fn relocate(
    root: &Path,
    target: &Target,
    source: &Path,
    destination: Option<&Path>,
    files: &Inventory,
    p: &Progress,
    commit: impl FnOnce(&str) -> Result<()>,
) -> Result<()> {
    check_root(source)?;
    epic::check_write_root(source)?;
    if let Some(dir) = destination {
        check_root(dir)?;
        epic::check_write_root(dir)?;
    }
    let steam = steam_protection::Guard::new(source, destination)?;
    let bytes = files
        .values()
        .try_fold(0u64, |sum, (size, _)| sum.checked_add(*size))
        .ok_or(PATH_ERROR)?;
    if files.is_empty() {
        return Err(CHECK);
    }
    p.total.store(bytes, Ordering::Relaxed);
    let mut changes = Vec::with_capacity(files.len());
    let mut buf = vec![0u8; 512 * 1024];
    for (rel, stamp @ (size, hash)) in files {
        p.check()?;
        let path = relative(rel.to_str().ok_or(PATH_ERROR)?)?;
        epic::check_write_relative(&path)?;
        steam.check_change(&path)?;
        let from = checked(source, &path)?;
        if !valid_file(&from, *size, hash, p)? {
            if destination.is_some() {
                return Err("Для переноса сначала восстановите изменённые или отсутствующие файлы");
            }
            p.add(*size, true);
            continue;
        }
        if let Some(dir) = destination {
            if checked(dir, &path)?.try_exists().map_err(|_| DISK_ERROR)? {
                return Err(OCCUPIED);
            }
            let stage = transaction::stage(dir, target)?;
            let to = checked(&stage, &path)?;
            if valid_file(&to, *size, hash, p)? {
                p.add(*size, true);
            } else {
                fs::create_dir_all(to.parent().ok_or(PATH_ERROR)?).map_err(|_| DISK_ERROR)?;
                if to.is_file() {
                    if let Ok(meta) = fs::symlink_metadata(&to) {
                        let mut perms = meta.permissions();
                        if perms.readonly() {
                            perms.set_readonly(false);
                            let _ = fs::set_permissions(&to, perms);
                        }
                    }
                    fs::remove_file(&to).map_err(|_| DISK_ERROR)?;
                }
                let mut input = fs::File::open(&from).map_err(|_| DISK_ERROR)?;
                let mut output = fs::File::create_new(&to).map_err(|_| DISK_ERROR)?;
                loop {
                    p.check()?;
                    let n = input.read(&mut buf).map_err(|_| DISK_ERROR)?;
                    if n == 0 {
                        break;
                    }
                    output.write_all(&buf[..n]).map_err(|_| DISK_ERROR)?;
                    p.add(n as u64, true);
                }
                output.sync_all().map_err(|_| DISK_ERROR)?;
                // The journal verifies the locked copy immediately before publication.
            }
        } else {
            p.add(*size, true);
        }
        changes.push(transaction::Change {
            path,
            existed: true,
            original: Some(stamp.clone()),
            incoming: destination.map(|_| stamp.clone()),
        });
    }
    transaction::Journal::new(target, source, destination, changes).execute(root, p, commit)
}
pub(super) fn run(target: &Target, dir: &Path, op: Operation, p: &Progress) -> Result<()> {
    let mut record = Record::load(target)
        .filter(|r| r.directory == dir)
        .ok_or(CHECK)?;
    let files = read_index(&record)?;
    let old = index_path(&record)?;
    let destination = match op {
        Operation::Move(root) if library::drive(dir) != library::drive(&root) => {
            check_root(&root)?;
            let disk = library::drive(&root);
            let (_, free) = crate::native::capacity(disk).ok_or(DISK_ERROR)?;
            if free < record.bytes {
                return Err(DISK_ERROR);
            }
            Some(root.join(key(target)))
        }
        Operation::Remove => None,
        _ => return Err(PATH_ERROR),
    };
    relocate(
        &registry(),
        target,
        dir,
        destination.as_deref(),
        &files,
        p,
        |id| {
            record.transaction = id.to_owned();
            if let Some(dest) = &destination {
                if record.entry.resolve(dest).is_none() {
                    return Err(NO_ENTRY);
                }
                if matches!(target, Target::Epic(_)) {
                    // The index we just copied pins the exact installed files.
                    // Never re-import an old EGL selection during a move.
                    record.epic_packages.detach_after_move();
                }
                record.directory = dest.clone();
                record.index = write_index(target, dest, &record.version, &files)?;
            } else {
                record.removed = true;
                record.retained_exe = record.executable_stamp();
                record.index.clear();
            }
            record.save(true)
        },
    )?;
    let _ = fs::remove_file(old);
    // Clean up any leftover staging dir, chunk layout hints, and empty game folder.
    cleanup_cancelled_stage(target, dir, true);
    if matches!(target, Target::Steam(_)) {
        let chunks = registry().join(format!("{}.chunks", key(target)));
        let _ = fs::remove_file(chunks);
    }
    Ok(())
}

impl Launcher {
    pub fn manage_storage(&mut self, i: usize, disk: Option<char>, cx: &mut Cx) {
        self.popup = D::None;
        let Some(g) = self.games.get(i) else { return };
        let Some(source) = g.sources.first() else {
            return;
        };
        if !g.installed()
            || self.game_in_use(g)
            || self.rt.starting.contains(&g.uid)
            || self
                .rt
                .transfers
                .iter()
                .any(|t| t.matches(&source.target) && t.phase != Phase::Update)
            || self.rt.installs.contains(&source.target)
        {
            self.notice("Дождитесь завершения загрузки и закройте игру");
            return;
        }
        if Record::load(&source.target)
            .is_none_or(|r| r.directory != source.dir || r.index.is_empty())
        {
            self.notice(CHECK);
            return;
        }
        let operation = if let Some(disk) = disk {
            let Some((folder, _)) = self.destinations(i).remove(&disk) else {
                self.notice("Папка на выбранном диске недоступна");
                return;
            };
            Operation::Move(folder)
        } else {
            Operation::Remove
        };
        let mut row = Transfer::pending(
            source.target.clone(),
            g.title.clone(),
            Some(library::drive(&source.dir)),
        );
        row.phase = Phase::Queued;
        row.requested = None;
        self.rt.installs.jobs.push(Job {
            owner: 0,
            receipt: None,
            row,
            dir: source.dir.clone(),
            stop: Arc::default(),
            cancel: false,
            resume: false,
            run_now: false,
            background: None,
            operation,
        });
        self.publish_jobs(cx);
        self.run_queue(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn relocate(
        source: &Path,
        destination: Option<&Path>,
        files: &Inventory,
        p: &Progress,
        commit: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let root = tempfile::tempdir().unwrap();
        super::relocate(
            root.path(),
            &Target::Steam(7),
            source,
            destination,
            files,
            p,
            |_| commit(),
        )
    }
    fn fixture() -> (tempfile::TempDir, Inventory) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("game.exe"), b"abc").unwrap();
        fs::write(dir.path().join("save.dat"), b"player").unwrap();
        let files = Inventory::from([(
            "game.exe".into(),
            (3, "a9993e364706816aba3e25717850c26c9cd0d89d".into()),
        )]);
        (dir, files)
    }
    #[test]
    fn patch_local_retired_files_report_reads_before_publication() {
        let root = tempfile::tempdir().unwrap();
        let (dir, mut old) = fixture();
        let game = Path::new("game.exe");
        let stamp = old[game].clone();
        for name in ["obsolete.pak", "mod.dll", "missing.pak", "resized.pak"] {
            old.insert(name.into(), stamp.clone());
        }
        fs::write(dir.path().join("obsolete.pak"), b"abc").unwrap();
        fs::write(dir.path().join("mod.dll"), b"mod").unwrap();
        fs::write(dir.path().join("resized.pak"), b"longer").unwrap();

        let p = super::super::tests::progress();
        let mut payload = transaction::Payload::default();
        assert!(payload
            .examine(game, &dir.path().join(game), stamp.0, &stamp.1, &p)
            .unwrap());
        p.total.store(stamp.0, Ordering::Relaxed);
        p.verified(stamp.0);
        p.set_download_bytes(0);
        let target = Target::Steam(7);
        let mut journal = transaction::Journal::new(&target, dir.path(), Some(dir.path()), vec![]);
        journal.plan_update(Some(&old), &payload, &p).unwrap();
        // Two candidates hashed, one unpinned file and two checks of the
        // obsolete file still pending. Missing and resized files cost no reads.
        let now = Instant::now();
        let mut sample = Sample::start(now);
        let mut row = Transfer::pending(target, "Game".into(), None);
        row.native_update = true;
        sample.update(&mut row, &p, now);
        assert_eq!(row.phase, Phase::Verifying);
        assert!(row.applying_changes());
        assert_eq!(row.local_counts(), Some((6, 15)));
        assert_eq!(row.display_counts(), (0, 0));
        journal
            .execute(root.path(), &p, |_| {
                let _guard = payload.lock_reused(dir.path(), &p)?;
                assert_eq!(p.apply_counts(), Some((12, 15)));
                Ok(())
            })
            .unwrap();
        sample.update(&mut row, &p, now + Duration::from_secs(1));
        assert_eq!(row.local_counts(), Some((15, 15)));
        assert_eq!(p.processed.load(Ordering::Relaxed), 18);
        assert_eq!(p.done.load(Ordering::Relaxed), stamp.0);
        assert_eq!(p.payload(), Some((0, 0)));
        assert_eq!(p.transferred(), 0);
        assert_eq!(fs::read(dir.path().join("mod.dll")).unwrap(), b"mod");
        assert_eq!(fs::read(dir.path().join("resized.pak")).unwrap(), b"longer");
        assert!(!dir.path().join("obsolete.pak").exists());
    }

    #[test]
    fn update_retires_only_unmodified_obsolete_files_after_commit() {
        let root = tempfile::tempdir().unwrap();
        let (dir, mut old) = fixture();
        let stamp = old[Path::new("game.exe")].clone();
        let new = Inventory::from([(PathBuf::from("GAME.EXE"), stamp.clone())]);
        for (name, data) in [("obsolete.pak", b"abc"), ("mod.dll", b"mod")] {
            fs::write(dir.path().join(name), data).unwrap();
            old.insert(name.into(), stamp.clone());
        }
        let p = super::super::tests::progress();
        let changes = retired(dir.path(), &old, &new, &p).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, Path::new("obsolete.pak"));
        let journal =
            transaction::Journal::new(&Target::Steam(7), dir.path(), Some(dir.path()), changes);
        let obsolete = dir.path().join("obsolete.pak");
        assert_eq!(
            journal.execute(root.path(), &p, |_| Err("commit failed")),
            Err("commit failed")
        );
        assert_eq!(fs::read(&obsolete).unwrap(), b"abc");
        fs::write(&obsolete, b"new").unwrap();
        assert!(journal.execute(root.path(), &p, |_| Ok(())).is_err());
        assert_eq!(fs::read(&obsolete).unwrap(), b"new");
        fs::write(&obsolete, b"abc").unwrap();
        journal.execute(root.path(), &p, |_| Ok(())).unwrap();
        assert!(!obsolete.exists());
        assert_eq!(fs::read(dir.path().join("game.exe")).unwrap(), b"abc");
        assert_eq!(fs::read(dir.path().join("mod.dll")).unwrap(), b"mod");
        assert_eq!(fs::read(dir.path().join("save.dat")).unwrap(), b"player");
    }

    #[test]
    fn steam_move_and_remove_protect_client_files_but_allow_common_games() {
        let (game, files) = fixture();
        let tmp = tempfile::tempdir().unwrap();
        let steam = tmp.path().join("Steam");
        let meta = steam.join("userdata");
        let progress = super::super::tests::progress();
        assert!(relocate(game.path(), Some(&meta), &files, &progress, || {
            panic!("protected move reached commit")
        })
        .is_err());
        assert!(!meta.exists());
        fs::create_dir_all(&meta).unwrap();
        let marker = meta.join("game.exe");
        fs::write(&marker, b"abc").unwrap();
        assert!(relocate(&meta, None, &files, &progress, || {
            panic!("protected removal reached commit")
        })
        .is_err());
        assert_eq!(fs::read(&marker).unwrap(), b"abc");
        let allowed = steam.join("steamapps/common/Game");
        relocate(game.path(), Some(&allowed), &files, &progress, || Ok(())).unwrap();
        assert_eq!(fs::read(allowed.join("game.exe")).unwrap(), b"abc");
        assert_eq!(fs::read(game.path().join("save.dat")).unwrap(), b"player");
    }

    #[test]
    fn move_and_remove_cannot_use_an_old_index_to_modify_epic_metadata() {
        let (game, mut files) = fixture();
        let store = game.path().join(".egstore");
        fs::create_dir(&store).unwrap();
        let marker = store.join("client.manifest");
        fs::write(&marker, b"abc").unwrap();
        let dest = tempfile::tempdir().unwrap();
        let protected = dest.path().join("com.epicgames.eglv2/cache");
        let progress = super::super::tests::progress();
        assert!(
            relocate(game.path(), Some(&protected), &files, &progress, || {
                panic!("protected destination reached commit")
            })
            .is_err()
        );
        assert!(!protected.exists());
        files.insert(
            ".egstore/client.manifest".into(),
            files[Path::new("game.exe")].clone(),
        );
        for destination in [None, Some(dest.path())] {
            assert!(relocate(game.path(), destination, &files, &progress, || {
                panic!("protected inventory entry reached commit")
            })
            .is_err());
        }
        assert_eq!(fs::read(marker).unwrap(), b"abc");
        assert_eq!(fs::read(game.path().join("game.exe")).unwrap(), b"abc");
    }

    #[test]
    fn move_preserves_saves_and_rolls_back_failure() {
        let (dir, files) = fixture();
        let to = tempfile::tempdir().unwrap();
        assert_eq!(
            relocate(
                dir.path(),
                Some(to.path()),
                &files,
                &super::super::tests::progress(),
                || Err("rollback")
            ),
            Err("rollback")
        );
        assert!(!to.path().join("game.exe").exists());
        assert!(dir.path().join("game.exe").exists());
        relocate(
            dir.path(),
            Some(to.path()),
            &files,
            &super::super::tests::progress(),
            || Ok(()),
        )
        .unwrap();
        assert_eq!(fs::read(to.path().join("game.exe")).unwrap(), b"abc");
        assert!(!dir.path().join("game.exe").exists());
        assert_eq!(fs::read(dir.path().join("save.dat")).unwrap(), b"player");
    }
    #[test]
    fn unmodified_game_files_only() {
        let (dir, mut files) = fixture();
        files.insert("mod.dll".into(), files[Path::new("game.exe")].clone());
        fs::write(dir.path().join("mod.dll"), b"xyz").unwrap();
        relocate(
            dir.path(),
            None,
            &files,
            &super::super::tests::progress(),
            || Ok(()),
        )
        .unwrap();
        assert!(!dir.path().join("game.exe").exists());
        assert_eq!(fs::read(dir.path().join("mod.dll")).unwrap(), b"xyz");
        assert!(dir.path().join("save.dat").exists());
    }
    #[test]
    fn move_does_not_replace_existing_files() {
        let (dir, files) = fixture();
        let (other, _) = fixture();
        assert_eq!(
            relocate(
                dir.path(),
                Some(other.path()),
                &files,
                &super::super::tests::progress(),
                || Ok(())
            ),
            Err(OCCUPIED)
        );
        assert!(dir.path().join("game.exe").exists());
        assert!(other.path().join("game.exe").exists());
    }
}
