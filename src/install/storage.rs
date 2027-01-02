use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(super) type Inventory = BTreeMap<PathBuf, (u64, String)>;
const CHECK: &str = "Сначала выберите «Проверить файлы» в меню игры";
const EPIC_CHECK: &str = "Для удаления игры Epic Games сначала выберите «Проверить файлы»";
const OVERLAP: &str = "Папка игры пересекается с другой установкой. Операция отменена.";
const CHANGED: &str = "Установка изменилась. Операция отменена. Выберите игру заново.";
const OCCUPIED: &str = "В папке назначения уже есть файлы игры";
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Operation {
    Install,
    Move { root: PathBuf, record: [u8; 32] },
    Remove { profile: u64, record: [u8; 32], verify: bool },
}
impl Operation {
    // Pin the exact publication the user confirmed, including its target,
    // directory, build, launch entry, transaction and inventory identity.
    fn removal(profile: u64, record: &Record, verify: bool) -> Result<Self> {
        Ok(Self::Remove { profile, record: Self::fingerprint(record)?, verify })
    }

    fn fingerprint(record: &Record) -> Result<[u8; 32]> {
        Ok(Sha256::digest(record.encoded()?).into())
    }

    fn moving(root: PathBuf, record: &Record) -> Result<Self> {
        Ok(Self::Move { root, record: Self::fingerprint(record)? })
    }

    pub(super) fn matches_profile(&self, current: u64, selected: u64) -> bool {
        match self {
            Self::Remove { profile, .. } => *profile == current && current == selected,
            _ => true,
        }
    }

    fn check_record(&self, live: &Record) -> Result<()> {
        let expected = match self {
            Self::Install => return Ok(()),
            Self::Remove { record, .. } | Self::Move { record, .. } => record,
        };
        if Self::fingerprint(live)? != *expected {
            return Err(CHANGED);
        }
        Ok(())
    }

    fn check_commit(&self, root: &Path, expected: &Record) -> Result<()> {
        let live = transaction::record(root, &expected.target)?.ok_or(CHANGED)?;
        // A move may have copied files for hours before taking the publication
        // lock. Never overwrite another install or retire its inventory.
        self.check_record(&live)?;
        exclusive_import(root, &live)
    }

    pub(super) fn completed(&self) -> &'static str {
        match self {
            Self::Install => "Установлено",
            Self::Move { .. } => "Перенесено",
            Self::Remove { .. } => "Удалено",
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
        if save_path(path) || retained.contains(&windows_key(path)) {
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

// On resume the verified staging files already occupy part of the target.
// Account for their space, but still verify each copy before publication.
fn staging_fits(stage: &Path, files: &Inventory, free: u64, p: &Progress) -> Result<bool> {
    check_root(stage)?;
    let mut needed = 0u64;
    for (rel, (size, _)) in files {
        p.check()?;
        let rel = relative(rel.to_str().ok_or(PATH_ERROR)?)?;
        let path = checked(stage, &rel)?;
        if !fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == *size) {
            needed = needed.checked_add(*size).ok_or(DISK_ERROR)?;
            if needed > free {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

const MOVE_REPAIR: &str =
    "Для переноса сначала восстановите изменённые или отсутствующие файлы";

// Hash exactly the bytes copied. Both the staged copy and the original
// are checked again under write-denying locks when publishing the move.
fn stage_move(
    from: &Path,
    to: &Path,
    size: u64,
    hash: &str,
    buf: &mut [u8],
    p: &Progress,
) -> Result<()> {
    let mut input = partial_file(from, false)?.ok_or(MOVE_REPAIR)?;
    if input.metadata().map_err(|_| DISK_ERROR)?.len() != size {
        return Err(MOVE_REPAIR);
    }
    if valid_file(to, size, hash, p)? {
        if !matches_contents(&mut input.take(size.saturating_add(1)), hash, Some(p))? {
            return Err(MOVE_REPAIR);
        }
        p.verified(size);
        return Ok(());
    }
    fs::create_dir_all(to.parent().ok_or(PATH_ERROR)?).map_err(|_| DISK_ERROR)?;
    if to.is_file() {
        p.discard_move_file(to)?;
    }
    let mut output = p.create_move_file(to)?;
    let result = (|| {
        use sha1::Digest;
        let mut digest = sha1::Sha1::new();
        let mut left = size;
        loop {
            p.check()?;
            let n = input.read(buf).map_err(|_| DISK_ERROR)?;
            if n == 0 {
                break;
            }
            left = left.checked_sub(n as u64).ok_or(MOVE_REPAIR)?;
            digest.update(&buf[..n]);
            output.write_all(&buf[..n]).map_err(|_| DISK_ERROR)?;
            p.add(n as u64, true);
        }
        if left != 0 || !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(hash) {
            return Err(MOVE_REPAIR);
        }
        output.sync_all().map_err(|_| DISK_ERROR)
    })();
    drop(output);
    if result.is_err() {
        let _ = p.discard_move_file(to);
    }
    result
}

// Only move verified files. A failed copy never removes the original.
// Saves, mods and modified files stay in the original directory.
fn relocate(
    root: &Path,
    target: &Target,
    source: &Path,
    destination: Option<&Path>,
    files: &Inventory,
    published: Option<std::time::SystemTime>,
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
    p.total.store(if destination.is_some() { bytes } else { 0 }, Ordering::Relaxed);
    let mut removal = transaction::removal::Plan::default();
    let mut changes = Vec::new();
    let mut buf = vec![0u8; if destination.is_some() { 512 * 1024 } else { 0 }];
    if destination.is_none() {
        p.removal_stage("Подготовка", files.len());
    }
    for (rel, stamp @ (size, hash)) in files {
        p.check()?;
        let path = relative(rel.to_str().ok_or(PATH_ERROR)?)?;
        epic::check_change(source, destination, &path)?;
        steam.check_change(&path)?;
        if destination.is_none() {
            // Keep the executable in the reversible journal. This also lets
            // retained_exe distinguish a modified launcher from a removed one.
            if save_path(&path)
                || (!path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                    && published.is_some_and(|time| removal.defer(source, &path, *size, time)))
            {
                p.removal_advanced();
                continue;
            }
        }
        let from = checked(source, &path)?;
        if let Some(dir) = destination {
            if checked(dir, &path)?.try_exists().map_err(|_| DISK_ERROR)? {
                return Err(OCCUPIED);
            }
            let stage = transaction::stage(dir, target)?;
            let to = checked(&stage, &path)?;
            stage_move(&from, &to, *size, hash, &mut buf, p)?;
        } else {
            let eligible = removal.verify_candidate(&from, *size, hash, p)?;
            p.removal_advanced();
            if !eligible {
                continue;
            }
        }
        changes.push(transaction::Change {
            path,
            existed: true,
            original: Some(stamp.clone()),
            incoming: destination.map(|_| stamp.clone()),
        });
    }
    transaction::Journal::new(target, source, destination, changes)
        .with_removal(removal)
        .execute(root, p, commit)
}

// Import records are discovery hints. A Steam build also needs its original
// depot manifests. The Epic disk cache has no independent asset digest without
// a fresh grant, so only a verified DASH inventory can authorize removal.
fn imported_app(record: &Record) -> Result<u32> {
    let app = match &record.target {
        Target::Steam(id) if library::is_steam_game_id(*id) => *id,
        Target::Epic(_) => return Err(EPIC_CHECK),
        _ => return Err(CHECK),
    };
    if !record.index.is_empty()
        || !record.transaction.is_empty()
        || record.removed
        || record.retained_exe.is_some()
        || !record.public_steam_dlc.is_empty()
        || !record.epic_packages.is_empty()
        || record.bytes == 0
        || record.version.parse::<u64>().unwrap_or_default() == 0
    {
        return Err(CHECK);
    }
    Ok(app)
}

// A publisher can include an initial save in a depot. Preserve these even
// if the player's current copy is byte-for-byte identical to the default.
pub(super) fn save_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("sav") || ext.eq_ignore_ascii_case("save"))
        || path.iter().any(|part| {
            [
                "save",
                "saves",
                "saved",
                "savedata",
                "savegame",
                "savegames",
                "save.dat",
                "savegame.dat",
                "userdata",
            ]
            .iter()
            .any(|name| part.eq_ignore_ascii_case(name))
        })
}

// Check the complete mounted inventory before selecting any files for the
// journal. Even a modified executable must never authorize this fallback.
fn verified_import(record: &Record, mut files: Inventory, p: &Progress) -> Result<Inventory> {
    let exe = record.entry.validate().map_err(|_| CHECK)?;
    if save_path(&exe) {
        return Err(CHECK);
    }
    let (path, _) = record.entry.resolve(&record.directory).ok_or(CHECK)?;
    let mut total = 0u64;
    let mut executable = None;
    for (rel, stamp @ (size, hash)) in &files {
        p.check()?;
        if relative(rel.to_str().ok_or(CHECK)?)? != *rel
            || hash.len() != 40
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || hash.bytes().all(|b| b == b'0')
            || hash.bytes().all(|b| b.eq_ignore_ascii_case(&b'f'))
        {
            return Err(CHECK);
        }
        total = total.checked_add(*size).ok_or(CHECK)?;
        if rel.as_os_str().eq_ignore_ascii_case(exe.as_os_str())
            && executable.replace(stamp).is_some()
        {
            return Err(CHECK);
        }
    }
    let (size, hash) = executable.ok_or(CHECK)?;
    if total != record.bytes || *size == 0 {
        return Err(CHECK);
    }
    let file = partial_file(&path, false)?.ok_or(CHECK)?;
    if file.metadata().map_err(|_| DISK_ERROR)?.len() != *size
        || !matches_contents_while(&mut file.take(size.saturating_add(1)), hash, None, || {
            p.check()
        })?
    {
        return Err(CHECK);
    }
    files.retain(|rel, _| !save_path(rel));
    Ok(files)
}

// A queued job may outlive the library snapshot. Recheck the DASH records
// under the publication lock as well, so a changed copy rolls back.
pub(super) fn exclusive_import(root: &Path, record: &Record) -> Result<()> {
    check_root(root)?;
    for entry in fs::read_dir(root).map_err(|_| DISK_ERROR)? {
        let path = entry.map_err(|_| DISK_ERROR)?.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        if !stem.starts_with("steam-") && !stem.starts_with("epic-") {
            continue;
        }
        let other: Record = transaction::read(&path)
            .map_err(|_| "Не удалось прочитать запись об установке. Обновите библиотеку.")?;
        if !other.removed
            && other.target != record.target
            && other.directory.is_absolute()
            && automatic::overlaps(&other.directory, &record.directory)
        {
            return Err(OVERLAP);
        }
    }
    Ok(())
}

pub(super) fn run(target: &Target, dir: &Path, op: Operation, p: &Progress) -> Result<()> {
    let removing = matches!(op, Operation::Remove { .. });
    let mut record = Record::load(target)
        .filter(|r| r.directory == dir)
        .ok_or(if removing { CHANGED } else { CHECK })?;
    op.check_record(&record)?;
    // Even an indexed game can come to share a directory with a second
    // installation. Check before staging and again under the commit lock.
    exclusive_import(&registry(), &record)?;
    let (files, old, revision) = if removing && record.index.is_empty() {
        let app = imported_app(&record)?;
        let revision = steam::baseline::removal_revision(dir, app, &record.version).ok_or(CHECK)?;
        let files = steam::baseline::removal_files(dir, app, &record.version).ok_or(CHECK)?;
        (
            verified_import(&record, files, p)?,
            None,
            Some((app, revision)),
        )
    } else {
        (read_index(&record)?, Some(index_path(&record)?), None)
    };
    let destination = match &op {
        Operation::Move { root, .. } if library::drive(dir) != library::drive(root) => {
            check_root(root)?;
            let dest = root.join(key(target));
            let (_, free) = crate::native::capacity(library::drive(root)).ok_or(DISK_ERROR)?;
            if free < record.bytes {
                let stage = transaction::stage(&dest, target)?;
                if !staging_fits(&stage, &files, free, p)? {
                    return Err(DISK_ERROR);
                }
            }
            Some(dest)
        }
        Operation::Remove { .. } => None,
        _ => return Err(PATH_ERROR),
    };
    let published = if matches!(op, Operation::Remove { verify: true, .. }) {
        // Explicit opt-in for modded games. Even an old, same-size archive
        // can differ from the depot after another depot was updated.
        None
    } else if let Some((_, rev)) = &revision {
        std::time::UNIX_EPOCH.checked_add(Duration::from_secs(rev.updated()))
    } else if removing && !record.transaction.is_empty() {
        fs::metadata(Record::path(target)).ok().and_then(|m| m.modified().ok())
    } else {
        None
    }.filter(|t| *t <= std::time::SystemTime::now());
    relocate(
        &registry(),
        target,
        dir,
        destination.as_deref(),
        &files,
        published,
        p,
        |id| {
            if let Some((app, before)) = revision {
                if steam::baseline::removal_revision(dir, app, &record.version) != Some(before) {
                    return Err(CHANGED);
                }
            }
            op.check_commit(&registry(), &record)?;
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
                // A profile switch can cancel the job during the final
                // manifest and overlap checks, after files moved to backup.
                p.check()?;
            }
            record.save(true)
        },
    )?;
    let Some(old) = old else {
        // Imports have no DASH-owned staging area or chunk hints to discard.
        let _ = fs::remove_dir(dir);
        return Ok(());
    };
    let _ = fs::remove_file(old);
    // Clean up any leftover staging dir, chunk layout hints, and empty game folder.
    cleanup_cancelled_stage(target, dir, true);
    if removing && matches!(target, Target::Steam(_)) {
        let chunks = registry().join(format!("{}.chunks", key(target)));
        let _ = fs::remove_file(chunks);
    }
    Ok(())
}

// A client may return the same directory with different casing. For a write
// operation require both spellings to resolve to the same ordinary directory,
// including on Windows volumes with case-sensitive subdirectories.
pub(super) fn selected_folder(installed: &Path, selected: &Path) -> bool {
    installed == selected
        || (library::discovery::same_folder(installed, selected)
            && check_root(selected).is_ok()
            && fs::canonicalize(selected).is_ok_and(|dir| {
                fs::canonicalize(installed).is_ok_and(|actual| actual == dir)
            }))
}

impl Launcher {
    pub fn manage_storage(&mut self, i: usize, disk: Option<char>, cx: &mut Cx) {
        self.queue_storage(i, disk, false, cx);
    }

    pub(crate) fn remove_checked(&mut self, i: usize, cx: &mut Cx) {
        self.queue_storage(i, None, true, cx);
    }

    fn queue_storage(&mut self, i: usize, disk: Option<char>, verify: bool, cx: &mut Cx) {
        self.popup = D::None;
        let Some(g) = self.games.get(i) else { return };
        let Some(source) = g.sources.first() else {
            return;
        };
        if !g.installed()
            || self.game_files_in_use(g, &source.target, &source.dir)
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
        let Some(record) =
            Record::load(&source.target).filter(|r| selected_folder(&r.directory, &source.dir))
        else {
            self.notice(CHECK);
            return;
        };
        if record.index.is_empty() {
            if disk.is_some() {
                self.notice(CHECK);
                return;
            }
            if let Err(message) = imported_app(&record) {
                self.notice(message);
                return;
            }
        }
        let overlaps = |target: &Target, dir: &Path| {
            target != &source.target && dir.is_absolute() && automatic::overlaps(dir, &source.dir)
        };
        if self
            .games
            .iter()
            .flat_map(|game| &game.sources)
            .any(|s| overlaps(&s.target, &s.dir))
            || self.rt.installs.jobs.iter().any(|j| overlaps(&j.row.target, &j.dir))
        {
            self.notice(OVERLAP);
            return;
        }
        let operation = if let Some(disk) = disk {
            let Some((folder, _)) = self.destinations(i).remove(&disk) else {
                self.notice("Папка на выбранном диске недоступна");
                return;
            };
            Operation::moving(folder, &record)
        } else {
            let profile = self.rt.profile_key;
            if profile != self.rt.selected_profile_key() {
                self.notice("Профиль изменился. Выберите игру заново.");
                return;
            }
            Operation::removal(profile, &record, verify)
        };
        let operation = match operation {
            Ok(op) => op,
            Err(message) => {
                self.notice(message);
                return;
            }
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
            // Use the spelling bound into the inventory and the queued proof.
            dir: record.directory,
            stop: Arc::default(),
            cancel: false,
            resume: false,
            run_now: false,
            play_during_session: false,
            move_files: Default::default(),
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
            None,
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
    fn imported(dir: &Path) -> Record {
        Record {
            target: Target::Steam(7),
            title: "Game".into(),
            directory: dir.to_owned(),
            entry: Entry {
                exe: "game.exe".into(),
                ..Default::default()
            },
            version: "17".into(),
            bytes: 3,
            index: String::new(),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: false,
            retained_exe: None,
            transaction: String::new(),
        }
    }

    #[test]
    fn steam_import_removes_only_verified_content_and_keeps_default_saves() {
        let (dir, mut files) = fixture();
        let mut record = imported(dir.path());
        let stamp = files[Path::new("game.exe")].clone();
        for (name, data) in [("mod.dll", b"xyz"), ("player.SAV", b"abc")] {
            fs::write(dir.path().join(name), data).unwrap();
            files.insert(name.into(), stamp.clone());
            record.bytes += stamp.0;
        }
        assert_eq!(imported_app(&record), Ok(7));
        let p = super::super::tests::progress();
        let approved = verified_import(&record, files, &p).unwrap();
        relocate(dir.path(), None, &approved, &p, || Ok(())).unwrap();
        assert!(!dir.path().join("game.exe").exists());
        for (name, data) in [("mod.dll", b"xyz"), ("player.SAV", b"abc")] {
            assert_eq!(fs::read(dir.path().join(name)).unwrap(), data);
        }
        assert_eq!(fs::read(dir.path().join("save.dat")).unwrap(), b"player");
    }

    #[test]
    #[ignore = "read-only check of installed Steam files, no journal or deletion"]
    fn steam_import_local_poe_inventory_only() {
        let path = std::env::var_os("DASH_POE_FIXTURE").expect("DASH_POE_FIXTURE");
        let dir = Path::new(&path);
        let mut record = imported(dir);
        record.entry.exe = "PathOfExileSteam.exe".into();
        record.target = Target::Steam(2694490);
        record.version = "27643583".into();
        record.bytes = 154852134505;
        let app = imported_app(&record).unwrap();
        let files = steam::baseline::removal_files(dir, app, &record.version).unwrap();
        let approved = verified_import(&record, files, &super::super::tests::progress()).unwrap();
        assert_eq!(approved.len(), 64475);
        assert!(approved.contains_key(Path::new("PathOfExileSteam.exe")));
        assert!(!approved.keys().any(|path| path.starts_with("logs")));
        let now = Instant::now();
        let rev = steam::baseline::removal_revision(dir, app, &record.version).unwrap();
        let time = std::time::UNIX_EPOCH + Duration::from_secs(rev.updated());
        let mut plan = transaction::removal::Plan::default();
        let mut skipped = 0u64;
        let mut n = 0;
        for (rel, (size, _)) in &approved {
            if !rel.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && plan.defer(dir, rel, *size, time)
            {
                skipped += *size;
                n += 1;
            }
        }
        println!("Read-only removal plan: {n} of {} files, {skipped} bytes without payload reads in {:?}", approved.len(), now.elapsed());
        assert!(skipped > 154_000_000_000);
    }

    #[test]
    fn incomplete_or_changed_import_never_authorizes_file_removal() {
        let (dir, files) = fixture();
        let mut record = imported(dir.path());
        let p = super::super::tests::progress();
        record.bytes += 1;
        assert_eq!(verified_import(&record, files.clone(), &p), Err(CHECK));
        record.bytes -= 1;
        let stamp = files[Path::new("game.exe")].clone();
        let other = Inventory::from([("another.exe".into(), stamp.clone())]);
        assert_eq!(verified_import(&record, other, &p), Err(CHECK));
        for name in ["GAME.EXE", "../game.exe"] {
            let mut ambiguous = files.clone();
            ambiguous.insert(name.into(), stamp.clone());
            record.bytes = 6;
            assert!(verified_import(&record, ambiguous, &p).is_err());
        }
        record.bytes = 3;
        fs::write(dir.path().join("game.exe"), b"mod").unwrap();
        assert_eq!(verified_import(&record, files, &p), Err(CHECK));
        assert_eq!(fs::read(dir.path().join("game.exe")).unwrap(), b"mod");
        record.transaction = "published".into();
        assert_eq!(imported_app(&record), Err(CHECK));
        record.transaction.clear();
        record.target = Target::Epic("ns:item:game".into());
        assert_eq!(imported_app(&record), Err(EPIC_CHECK));
    }

    #[test]
    fn imported_removal_rolls_back_if_another_game_claims_the_folder() {
        let (dir, files) = fixture();
        let root = tempfile::tempdir().unwrap();
        let record = imported(dir.path());
        let live = root.path().join("steam-7.json");
        fs::write(&live, record.encoded().unwrap()).unwrap();
        exclusive_import(root.path(), &record).unwrap();
        let p = super::super::tests::progress();
        let approved = verified_import(&record, files, &p).unwrap();
        let mut other = imported(&dir.path().join("nested"));
        other.target = Target::Steam(8);
        let result = relocate(dir.path(), None, &approved, &p, || {
            fs::write(root.path().join("steam-8.json"), other.encoded()?).unwrap();
            exclusive_import(root.path(), &record)
        });
        assert_eq!(result, Err(OVERLAP));
        assert_eq!(fs::read(dir.path().join("game.exe")).unwrap(), b"abc");
    }

    #[test]
    fn indexed_removal_and_move_roll_back_when_another_game_claims_the_source() {
        for moving in [false, true] {
            let (dir, files) = fixture();
            let root = tempfile::tempdir().unwrap();
            let dest = tempfile::tempdir().unwrap();
            let mut record = imported(dir.path());
            record.index = "a".repeat(64);
            record.transaction = "1".into();
            fs::write(root.path().join("steam-7.json"), record.encoded().unwrap()).unwrap();
            let op = if moving {
                Operation::moving(dest.path().to_owned(), &record).unwrap()
            } else {
                Operation::removal(7, &record, true).unwrap()
            };
            op.check_commit(root.path(), &record).unwrap();
            let mut other = imported(dir.path());
            other.target = Target::Steam(8);
            let p = super::super::tests::progress();
            let result = relocate(dir.path(), moving.then_some(dest.path()), &files, &p, || {
                fs::write(root.path().join("steam-8.json"), other.encoded()?).unwrap();
                op.check_commit(root.path(), &record)
            });
            assert_eq!(result, Err(OVERLAP));
            assert_eq!(fs::read(dir.path().join("game.exe")).unwrap(), b"abc");
            assert!(!dest.path().join("game.exe").exists());
        }
    }

    #[test]
    fn storage_selection_accepts_only_aliases_of_the_recorded_copy() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Installed");
        fs::create_dir(&dir).unwrap();
        let alias = root.path().join(r".\iNsTaLlEd\\.");
        assert!(selected_folder(&dir, &alias));
        assert!(!selected_folder(&dir, &root.path().join("Installed2")));
        assert!(!selected_folder(&dir, &root.path().join("OTHER/../Installed")));
    }

    #[test]
    fn queued_removal_pins_the_profile_path_build_and_publication() {
        let record = imported(Path::new(r"D:\Games\Example"));
        let op = Operation::removal(7, &record, false).unwrap();
        assert!(op.matches_profile(7, 7));
        assert!(!op.matches_profile(7, 8));
        assert!(!op.matches_profile(8, 8));
        assert!(Operation::Install.matches_profile(7, 8));
        assert!(Operation::moving("E:\\Games".into(), &record).unwrap().matches_profile(7, 8));
        op.check_record(&record).unwrap();
        let mut changed = record.clone();
        changed.directory = r"E:\Games\Example".into();
        assert_eq!(op.check_record(&changed), Err(CHANGED));
        changed = record.clone();
        changed.version = "18".into();
        assert_eq!(op.check_record(&changed), Err(CHANGED));
        changed = record.clone();
        changed.index = "a".repeat(64);
        changed.transaction = "1".into();
        assert_eq!(op.check_record(&changed), Err(CHANGED));
        let indexed = Operation::removal(7, &changed, true).unwrap();
        changed.transaction = "2".into();
        assert_eq!(indexed.check_record(&changed), Err(CHANGED));
    }

    #[test]
    fn removal_rolls_back_if_the_publication_changes_during_verification() {
        let (dir, files) = fixture();
        let root = tempfile::tempdir().unwrap();
        let mut record = imported(dir.path());
        record.index = "a".repeat(64);
        record.transaction = "1".into();
        let op = Operation::removal(7, &record, false).unwrap();
        let live = root.path().join("steam-7.json");
        assert_eq!(op.check_commit(root.path(), &record), Err(CHANGED));
        fs::write(&live, record.encoded().unwrap()).unwrap();
        op.check_commit(root.path(), &record).unwrap();
        let p = super::super::tests::progress();
        let result = relocate(dir.path(), None, &files, &p, || {
            record.transaction = "2".into();
            fs::write(&live, record.encoded()?).unwrap();
            op.check_commit(root.path(), &record)
        });
        assert_eq!(result, Err(CHANGED));
        assert_eq!(fs::read(dir.path().join("game.exe")).unwrap(), b"abc");
        assert_eq!(fs::read(live).unwrap(), record.encoded().unwrap());
    }

    #[test]
    fn move_rolls_back_if_another_publication_supersedes_the_copy() {
        let (dir, files) = fixture();
        let root = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let mut original = imported(dir.path());
        original.index = "a".repeat(64);
        original.transaction = "1".into();
        let op = Operation::moving(dest.path().to_owned(), &original).unwrap();
        let live = root.path().join("steam-7.json");
        fs::write(&live, original.encoded().unwrap()).unwrap();
        op.check_commit(root.path(), &original).unwrap();
        let mut newer = original.clone();
        newer.transaction = "2".into();
        assert_eq!(op.check_record(&newer), Err(CHANGED));
        let p = super::super::tests::progress();
        let result = relocate(dir.path(), Some(dest.path()), &files, &p, || {
            fs::write(&live, newer.encoded()?).unwrap();
            op.check_commit(root.path(), &original)
        });
        assert_eq!(result, Err(CHANGED));
        assert_eq!(fs::read(dir.path().join("game.exe")).unwrap(), b"abc");
        assert!(!dest.path().join("game.exe").exists());
        assert_eq!(fs::read(live).unwrap(), newer.encoded().unwrap());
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
    fn move_hashes_during_copy_and_rejects_modified_input_before_publication() {
        let (dir, files) = fixture();
        let dest = tempfile::tempdir().unwrap();
        let from = dir.path().join("game.exe");
        let to = dest.path().join("game.exe");
        let partial = transaction::stage(dest.path(), &Target::Steam(7)).unwrap().join("game.exe");
        for data in [b"bad".as_slice(), b"ab", b"abcd"] {
            fs::write(&from, data).unwrap();
            let p = super::super::tests::progress();
            let result = relocate(dir.path(), Some(dest.path()), &files, &p, || {
                panic!("unexpected commit")
            });
            assert_eq!(result, Err(MOVE_REPAIR));
            assert!(!to.exists() && !partial.exists());
            assert_eq!(fs::read(&from).unwrap(), data);
        }
        fs::write(&from, b"abc").unwrap();
        let p = super::super::tests::progress();
        relocate(dir.path(), Some(dest.path()), &files, &p, || Ok(())).unwrap();
        // Copy and hash once, verify the locked incoming and original, then
        // recheck the tiny unpinned backup. No pre-copy pass over the source.
        assert_eq!(p.processed.load(Ordering::Relaxed), 4 * 3);
        assert_eq!(p.transferred(), 0);
        assert_eq!(fs::read(to).unwrap(), b"abc");
        assert!(!from.exists());
    }

    #[test]
    fn resumed_move_preserves_indexed_saves_and_counts_each_read_once() {
        let (dir, mut files) = fixture();
        let dest = tempfile::tempdir().unwrap();
        let stage = transaction::stage(dest.path(), &Target::Steam(7)).unwrap();
        fs::create_dir_all(&stage).unwrap();
        let save = Path::new("slot.SAV");
        fs::write(dir.path().join(save), b"abc").unwrap();
        files.insert(save.to_owned(), files[Path::new("game.exe")].clone());
        for path in files.keys() {
            fs::write(stage.join(path), b"abc").unwrap();
        }
        let p = super::super::tests::progress();
        relocate(dir.path(), Some(dest.path()), &files, &p, || {
            assert!(dir.path().join(save).is_file());
            Ok(())
        }).unwrap();
        assert_eq!(fs::read(dir.path().join(save)).unwrap(), b"abc");
        assert_eq!(fs::read(dest.path().join(save)).unwrap(), b"abc");
        assert!(!dir.path().join("game.exe").exists());
        assert_eq!(p.done.load(Ordering::Relaxed), 6);
        // Two source checks, two staging checks, only the exe has a backup.
        assert_eq!(p.processed.load(Ordering::Relaxed), 4 * 6 + 3);
    }

    #[test]
    fn removal_without_snapshot_preserves_hard_links_and_rolls_back() {
        let (dir, mut files) = fixture();
        let source = dir.path();
        let stamp = files[Path::new("game.exe")].clone();
        for (name, data) in [("link.pak", b"abc"), ("changed.pak", b"mod")] {
            fs::write(source.join(name), data).unwrap();
            files.insert(name.into(), stamp.clone());
        }
        fs::hard_link(source.join("link.pak"), source.join("extra")).unwrap();
        let p = super::super::tests::progress();
        assert_eq!(
            relocate(source, None, &files, &p, || {
                assert!(!source.join("game.exe").exists());
                assert!(source.join("link.pak").exists());
                Err("commit failed")
            }),
            Err("commit failed")
        );
        assert_eq!(fs::read(source.join("game.exe")).unwrap(), b"abc");
        assert!(p.backup_note.get().is_none());
        let p = super::super::tests::progress();
        relocate(source, None, &files, &p, || Ok(())).unwrap();
        assert!(!source.join("game.exe").exists());
        for name in ["link.pak", "extra"] {
            assert_eq!(fs::read(source.join(name)).unwrap(), b"abc");
        }
        assert_eq!(fs::read(source.join("changed.pak")).unwrap(), b"mod");
        assert_eq!(fs::read(source.join("save.dat")).unwrap(), b"player");
        assert!(p.backup_note.get().is_some());
    }

    #[test]
    fn fast_removal_skips_payloads_preserves_saves_and_waits_for_commit() {
        let root = tempfile::tempdir().unwrap();
        let (dir, mut files) = fixture();
        let source = dir.path();
        let pack = source.join("large.pak");
        let size = 1u64 << 30;
        fs::File::create(&pack).unwrap().set_len(size).unwrap();
        files.insert("large.pak".into(), (size, "0".repeat(40)));
        let stamp = files[Path::new("game.exe")].clone();
        for path in ["Player.SAV", "changing.pak", "link.pak"] {
            fs::write(source.join(path), b"abc").unwrap();
            files.insert(path.into(), stamp.clone());
        }
        fs::write(source.join("settings.ini"), b"cfg").unwrap();
        files.insert("settings.ini".into(), stamp.clone());
        fs::hard_link(source.join("link.pak"), source.join("extra")).unwrap();
        let time = std::time::SystemTime::now() + Duration::from_secs(2);
        let target = Target::Steam(7);
        let p = super::super::tests::progress();
        let failed = super::relocate(root.path(), &target, source, None, &files, Some(time), &p, |_| {
            assert!(pack.exists());
            Err("commit failed")
        });
        assert_eq!(failed, Err("commit failed"));
        assert_eq!(*p.removal.lock().unwrap(), Some(("Сверка файлов", 1, 1)));
        assert!(pack.exists() && source.join("game.exe").exists());
        let p = super::super::tests::progress();
        super::relocate(root.path(), &target, source, None, &files, Some(time), &p, |_| {
            assert!(pack.exists());
            fs::rename(source.join("changing.pak"), source.join("before")).unwrap();
            fs::write(source.join("changing.pak"), b"new").unwrap();
            Ok(())
        }).unwrap();
        assert!(!pack.exists() && !source.join("game.exe").exists());
        // The metadata pass also queues the hard link. It is counted as
        // processed when its handle check preserves it, just like the changed pack.
        assert_eq!(*p.removal.lock().unwrap(), Some(("Удаление файлов", 4, 4)));
        assert_eq!(p.total.load(Ordering::Relaxed), 0);
        assert_eq!(p.done.load(Ordering::Relaxed), 0);
        assert!(p.processed.load(Ordering::Relaxed) < 1024);
        assert_eq!(fs::read(source.join("changing.pak")).unwrap(), b"new");
        assert_eq!(fs::read(source.join("settings.ini")).unwrap(), b"cfg");
        for path in ["Player.SAV", "link.pak", "extra"] {
            assert_eq!(fs::read(source.join(path)).unwrap(), b"abc");
        }
        assert!(p.backup_note.get().is_some());
    }

    #[test]
    #[ignore = "local NTFS performance check with disposable inventory"]
    fn synthetic_uninstall_without_payload_scan() {
        let root = tempfile::tempdir().unwrap();
        let (dir, mut files) = fixture();
        let p = super::super::tests::progress();
        let n = 4096;
        let size = 1024 * 1024;
        for i in 0..n {
            let path = PathBuf::from(format!(r"Bundles\{}\{i}.bundle.bin", i / 256));
            let out = dir.path().join(&path);
            if i % 256 == 0 {
                fs::create_dir_all(out.parent().unwrap()).unwrap();
            }
            fs::File::create_new(out).unwrap().set_len(size).unwrap();
            files.insert(path, (size, "0".repeat(40)));
        }
        let start = Instant::now();
        super::relocate(root.path(), &Target::Steam(7), dir.path(), None, &files,
            Some(std::time::SystemTime::now() + Duration::from_secs(2)), &p, |_| Ok(())).unwrap();
        let read = p.processed.load(Ordering::Relaxed);
        println!("Removed {n} assets in {:?}, {read} payload bytes on meter", start.elapsed());
        let total = files.len() as u64;
        assert_eq!(*p.removal.lock().unwrap(), Some(("Удаление файлов", total, total)));
        assert!(p.backup_note.get().is_none());
        assert!(!dir.path().join("Bundles").exists());
        assert_eq!(fs::read(dir.path().join("save.dat")).unwrap(), b"player");
        assert!(read < 1024);
    }

    #[test]
    fn move_reserves_only_unstaged_space_and_updates_preserve_saves() {
        let (dir, mut files) = fixture();
        let p = super::super::tests::progress();
        let stamp = files[Path::new("game.exe")].clone();
        files.insert("Player.SAV".into(), stamp.clone());
        assert!(staging_fits(dir.path(), &files, 3, &p).unwrap());
        assert!(!staging_fits(dir.path(), &files, 2, &p).unwrap());
        fs::write(dir.path().join("Player.SAV"), b"abc").unwrap();
        let new = Inventory::from([("game.exe".into(), stamp)]);
        assert!(retired(dir.path(), &files, &new, &p).unwrap().is_empty());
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
