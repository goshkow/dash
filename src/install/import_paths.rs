use super::*;
use crate::model::{Game, Store};

fn epic_target(app: &str) -> bool {
    app.len() <= 320
        && crate::model::epic_item(app).is_some()
        && app.split(':').all(|part| {
            !part.trim().is_empty()
                && !matches!(part, "." | "..")
                && !part.contains(['/', '\\', '?', '#', '%'])
                && !part.chars().any(char::is_control)
        })
}

// A missing executable is never a launch grant. Recover the repair location
// only for a DASH publication with a matching index and surviving content.
fn repairable(record: &Record, load: impl FnOnce(&Record) -> Result<Inventory>) -> bool {
    // Epic build labels are opaque. The index digest binds the full label,
    // catalog identity and directory, independently of any launcher metadata.
    let published = match &record.target {
        Target::Steam(id) => {
            library::is_steam_game_id(*id) && record.version.parse::<u64>().unwrap_or_default() != 0
        }
        Target::Epic(app) => {
            epic_target(app)
                && !record.version.trim().is_empty()
                && !record.version.chars().any(char::is_control)
                && record.public_steam_dlc.is_empty()
        }
        _ => false,
    };
    if !published
        || record.removed
        || record.retained_exe.is_some()
        || record.transaction.is_empty()
        || record.index.is_empty()
        || !is_local_folder(&record.directory)
    {
        return false;
    }
    let Ok(exe) = record.entry.validate() else {
        return false;
    };
    if !checked(&record.directory, &exe).is_ok_and(|p| matches!(p.try_exists(), Ok(false))) {
        return false;
    }
    let work = record.entry.working.trim();
    if !matches!(work, "" | ".")
        && relative(work)
            .and_then(|p| checked(&record.directory, &p))
            .is_err()
    {
        return false;
    }
    let Ok(files) = load(record) else {
        return false;
    };
    // Keep discovery cheap even when the remaining content includes large
    // archives. Only the explicit repair will verify the entire installation.
    const BUDGET: u64 = 4 * 1024 * 1024;
    let mut total = 0u64;
    let mut indexed = false;
    let mut candidates = Vec::new();
    for (path, (size, hash)) in &files {
        let Some(next) = total.checked_add(*size) else {
            return false;
        };
        total = next;
        if !path
            .to_str()
            .is_some_and(|s| relative(s).as_ref() == Ok(path))
            || hash.len() != 40
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return false;
        }
        if path.as_os_str().eq_ignore_ascii_case(exe.as_os_str()) {
            if indexed || *size == 0 {
                return false;
            }
            indexed = true;
        } else if (1..=BUDGET).contains(size) {
            candidates.push((*size, path, hash));
        }
    }
    if !indexed || total != record.bytes {
        return false;
    }
    candidates.sort_unstable_by_key(|&(size, _, _)| size);
    let mut remaining = BUDGET;
    let mut checked_count = 0usize;
    for (size, path, hash) in candidates {
        if checked_count >= 32 || size > remaining {
            break;
        }
        let Ok(Some(file)) = checked(&record.directory, path).and_then(|p| partial_file(&p, false))
        else {
            continue;
        };
        if !file.metadata().is_ok_and(|m| m.len() == size) {
            continue;
        }
        checked_count += 1;
        remaining -= size;
        if matches_contents(&mut file.take(size + 1), hash, None).unwrap_or(false) {
            return true;
        }
    }
    // Bound the entire fallback, not each file separately. Several damaged
    // archives must not turn library discovery into a full integrity scan.
    const LARGE_BUDGET: u64 = 64 * 1024 * 1024;
    let mut remaining = LARGE_BUDGET;
    for (path, (size, hash)) in &files {
        if *size <= BUDGET || (*size <= LARGE_BUDGET && *size > remaining)
            || path.as_os_str().eq_ignore_ascii_case(exe.as_os_str())
        {
            continue;
        }
        let Ok(Some(file)) = checked(&record.directory, path).and_then(|p| partial_file(&p, false))
        else {
            continue;
        };
        if file.metadata().is_ok_and(|m| m.len() == *size) {
            if *size <= LARGE_BUDGET {
                remaining -= size;
                if matches_contents(&mut file.take(*size + 1), hash, None).unwrap_or(false) {
                    return true;
                }
            } else {
                // Exact indexed size match of a large archive confirms presence for repair.
                return true;
            }
        }
    }
    false
}

/// A verified local entry can supply the installed copy even before a license
/// snapshot exists. It never supplies an owner (see Runtime::owners).
/// Returns true only if we attached a damaged copy for repair.
pub(super) fn restore_record(games: &mut Vec<Game>, record: &Record) -> bool {
    restore_with_index(games, record, |record| {
        let path = storage::index_path(record)?;
        let meta = fs::symlink_metadata(path).map_err(|_| DISK_ERROR)?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() > 16 * 1024 * 1024 {
            return Err(PATH_ERROR);
        }
        storage::read_index(record)
    })
}

fn restore_with_index(
    games: &mut Vec<Game>,
    record: &Record,
    load: impl FnOnce(&Record) -> Result<Inventory>,
) -> bool {
    let repair = !record.removed && record.entry.resolve(&record.directory).is_none();
    if repair {
        // Check before matching an existing license-only row as well. A
        // different game's directory must never become our repair target.
        if games.iter().flat_map(|g| &g.sources).any(|s| {
            s.target != record.target
                && s.dir.is_absolute()
                && automatic::overlaps(&s.dir, &record.directory)
        }) || !repairable(record, load)
        {
            return false;
        }
    }
    if let Some(game) = games
        .iter_mut()
        .find(|g| g.sources.iter().any(|s| s.target == record.target))
    {
        if game
            .sources
            .iter_mut()
            .any(|s| restore_source(s, record, repair))
        {
            let slot = game
                .sources
                .iter()
                .position(|s| s.dir.is_absolute())
                .unwrap_or_default();
            library::select(game, slot);
            return repair;
        }
        return false;
    }
    if record.removed || !record.directory.is_absolute() {
        return false;
    }
    // A legacy Epic manifest can identify the same location by artifact alone.
    // Avoid duplicating its byte count or associating an ambiguous catalog ID.
    if games
        .iter()
        .flat_map(|g| &g.sources)
        .any(|s| s.target.store() == record.target.store() && s.dir == record.directory)
    {
        return false;
    }
    let title = record.title.trim();
    let title = if !title.is_empty() && title.len() <= 512 && !title.chars().any(char::is_control) {
        title
    } else {
        record
            .directory
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
    };
    if title.is_empty() {
        return false;
    }
    let i = match &record.target {
        Target::Steam(id) if library::is_steam_game_id(*id) => {
            let i = library::index(games, *id, title, Store::Steam, format!("steam:{id}"));
            let g = &mut games[i];
            g.steam = *id;
            if g.key == "custom" {
                g.key = crate::art::register(format!("steam-{id}"), Default::default());
            }
            i
        }
        Target::Epic(app) if epic_target(app) => library::epic_game_index(games, title, app),
        _ => return false,
    };
    let g = &mut games[i];
    let previous = g
        .sources
        .first()
        .filter(|s| s.dir.is_absolute())
        .map(|s| s.target.clone());
    library::attach(
        g,
        Launch {
            target: record.target.clone(),
            dir: record.directory.clone(),
            bytes: record.bytes,
        },
    );
    if let Some(slot) = previous.and_then(|t| g.sources.iter().position(|s| s.target == t)) {
        library::select(g, slot);
    }
    repair
}

// Only an installation published with a DASH inventory has priority over
// the location found by the client. An import is a fallback for offline use.
fn restore_source(source: &mut Launch, record: &Record, repair: bool) -> bool {
    if source.target != record.target {
        return false;
    }
    let same_dir = || super::storage::selected_folder(&record.directory, &source.dir);
    if record.removed {
        if !same_dir() || !record.still_removed() {
            return false;
        }
        source.dir.clear();
        source.bytes = 0;
        return true;
    }
    if record.index.is_empty()
        && source.dir.is_absolute()
        && (source.bytes != 0 || !same_dir())
    {
        return false;
    }
    if repair && source.dir.is_absolute() && !same_dir() {
        return false;
    }
    source.dir.clone_from(&record.directory);
    source.bytes = record.bytes;
    true
}

fn imported(record: &Record) -> bool {
    record.index.is_empty()
        && record.transaction.is_empty()
        && !record.removed
        && record.retained_exe.is_none()
        && record.public_steam_dlc.is_empty()
}

pub(super) struct Import {
    pub(super) record: Record,
    pub(super) owner: u64,
    previous: Option<Vec<u8>>,
}

impl Import {
    pub(super) fn plan(
        mut record: Record,
        owner: Option<u64>,
        old: Option<&Record>,
    ) -> Option<Self> {
        let owner = owner?;
        if !imported(&record)
            || record.version.trim().is_empty()
            || old.is_some_and(|r| r.target != record.target || !imported(r))
        {
            return None;
        }
        if let Target::Epic(app) = &record.target {
            record.entry.args.clear();
            record.epic_packages = epic::Packages::read(app, &record.directory, old).ok()?;
        }
        let previous = old.map(Record::encoded).transpose().ok()?;
        if previous.as_ref() == Some(&record.encoded().ok()?) {
            return None;
        }
        Some(Self {
            record,
            owner,
            previous,
        })
    }

    pub(super) fn commit(self, root: &Path) -> Result<()> {
        let r = self.record;
        // Share the publication lock with install, move, remove and recovery.
        // Record::load hides tombstones and unavailable directories, so compare
        // the complete registry state captured before reading client metadata.
        let _lock = transaction::PUBLICATION
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        transaction::ready_at(root, &r.target)?;
        let current = transaction::record(root, &r.target)?;
        if current.as_ref().map(Record::encoded).transpose()? != self.previous {
            return Err(BUSY);
        }
        r.entry.resolve(&r.directory).ok_or(NO_ENTRY)?;
        let confirmed = match &r.target {
            Target::Steam(id) => library::installed_build(&r.directory, *id)
                .is_some_and(|version| version == r.version),
            Target::Epic(app) => {
                if r.epic_packages != epic::Packages::read(app, &r.directory, current.as_ref())? {
                    return Err(BUSY);
                }
                epic::local_entry(app, &r.directory).is_some_and(|(entry, version)| {
                    version == r.version
                        && entry.exe == r.entry.exe
                        && entry.working == r.entry.working
                })
            }
            _ => false,
        };
        if !confirmed {
            return Err(PATH_ERROR);
        }
        transaction::write(
            &root.join(format!("{}.json", key(&r.target))),
            &r.encoded()?,
            current.is_some(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(root: &Path, folder: &str) -> Record {
        let directory = root.join("steamapps/common").join(folder);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("game.exe"), b"fixture").unwrap();
        Record {
            title: String::new(),
            target: Target::Steam(42),
            directory,
            entry: Entry {
                exe: "game.exe".into(),
                ..Default::default()
            },
            version: "17".into(),
            bytes: 7,
            index: String::new(),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: false,
            retained_exe: None,
            transaction: String::new(),
        }
    }

    #[test]
    fn missing_steam_exe_recovers_only_a_verified_repair_location() {
        use sha1::{Digest, Sha1};
        let temp = tempfile::tempdir().unwrap();
        let mut r = copy(temp.path(), "Recover");
        r.index = "a".repeat(64);
        r.transaction = "published".into();
        let data = r.directory.join("game.dat");
        fs::write(&data, b"assets").unwrap();
        fs::remove_file(r.directory.join("game.exe")).unwrap();
        r.bytes += 6;
        let files = Inventory::from([
            (
                PathBuf::from("game.exe"),
                (7, format!("{:x}", Sha1::digest(b"fixture"))),
            ),
            (
                PathBuf::from("game.dat"),
                (6, format!("{:x}", Sha1::digest(b"assets"))),
            ),
        ]);
        let mut games = Vec::new();
        assert!(restore_with_index(&mut games, &r, |_| Ok(files.clone())));
        assert_eq!(games[0].sources[0].dir, r.directory);
        assert_eq!(games[0].sources[0].bytes, r.bytes);
        assert!(r.entry.resolve(&r.directory).is_none());
        games[0].sources[0].dir.clear();
        assert!(restore_with_index(&mut games, &r, |_| Ok(files.clone())));
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].sources[0].dir, r.directory);

        // A live installation elsewhere wins over a broken DASH copy.
        let other = copy(temp.path(), "Active");
        games[0].sources[0].dir = other.directory.clone();
        assert!(!restore_with_index(&mut games, &r, |_| Ok(files.clone())));
        assert_eq!(games[0].sources[0].dir, other.directory);
        let mut empty = Vec::new();
        assert!(!restore_with_index(&mut empty, &r, |_| Err(PATH_ERROR)));
        let mut missing_entry = files.clone();
        missing_entry.remove(Path::new("game.exe"));
        assert!(!restore_with_index(&mut empty, &r, |_| Ok(missing_entry)));
        let mut unsafe_index = files.clone();
        unsafe_index.insert(PathBuf::from("../foreign"), (0, "0".repeat(40)));
        assert!(!restore_with_index(&mut empty, &r, |_| Ok(unsafe_index)));
        let mut imported = r.clone();
        imported.index.clear();
        assert!(!restore_with_index(&mut empty, &imported, |_| panic!()));
        fs::hard_link(&data, temp.path().join("shared.dat")).unwrap();
        assert!(!restore_with_index(&mut empty, &r, |_| Ok(files.clone())));
        fs::remove_file(&data).unwrap();
        fs::write(&data, b"broken").unwrap();
        assert!(!restore_with_index(&mut empty, &r, |_| Ok(files)));
        assert!(empty.is_empty());
    }

    #[test]
    fn missing_epic_exe_recovers_a_published_inventory_without_client_metadata() {
        use sha1::{Digest, Sha1};
        let temp = tempfile::tempdir().unwrap();
        let mut r = copy(temp.path(), "Epic Copy");
        r.target = Target::Epic("studio:item:Win64".into());
        r.version = "++Studio+Release-CL-187.4-Windows".into();
        r.transaction = "ab-cd".into();
        r.index = "b".repeat(64);
        let dir = &r.directory;
        fs::create_dir(dir.join("Content")).unwrap();
        fs::write(dir.join("Content/data.pak"), b"assets").unwrap();
        r.bytes += 6;

        // Build the same inventory as epic::download, with an uppercase SHA-1
        // and a nested path. Only the inventory survives with the DASH record.
        let mut payload = transaction::Payload::default();
        let meter = crate::install::tests::progress();
        for (name, data) in [
            ("game.exe", b"fixture".as_slice()),
            ("Content/data.pak", b"assets".as_slice()),
        ] {
            let rel = relative(name).unwrap();
            let hash = format!("{:X}", Sha1::digest(data));
            assert!(payload
                .examine(&rel, &dir.join(&rel), data.len() as u64, &hash, &meter)
                .unwrap());
        }
        let files = payload.inventory;
        fs::remove_file(dir.join("game.exe")).unwrap();
        let mut games = Vec::new();
        assert!(restore_with_index(&mut games, &r, |_| Ok(files.clone())));
        assert_eq!(games[0].sources[0].target, r.target);
        assert_eq!(games[0].sources[0].dir, *dir);
        assert_eq!(games[0].sources[0].bytes, r.bytes);
        assert!(r.entry.resolve(dir).is_none());
        games[0].sources[0].dir.clear();
        assert!(restore_with_index(&mut games, &r, |_| Ok(files.clone())));
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].sources.len(), 1);

        let mut empty = Vec::new();
        assert!(!restore_with_index(&mut empty, &r, |_| Err(PATH_ERROR)));
        let mut unsafe_index = files.clone();
        unsafe_index.insert(PathBuf::from("../foreign"), (0, "0".repeat(40)));
        assert!(!restore_with_index(&mut empty, &r, |_| Ok(unsafe_index)));
        fs::write(dir.join("Content/data.pak"), b"broken").unwrap();
        assert!(!restore_with_index(&mut empty, &r, |_| Ok(files)));
        assert!(empty.is_empty());
    }

    #[test]
    fn epic_repair_rejects_an_ambiguous_directory_or_unqualified_source_before_reading() {
        let temp = tempfile::tempdir().unwrap();
        let mut r = copy(temp.path(), "Repair");
        r.index = "b".repeat(64);
        r.transaction = "ab-cd".into();
        fs::remove_file(r.directory.join("game.exe")).unwrap();
        let mut games = Vec::new();
        for app in ["artifact", "ns::artifact", "ns:item:../other", "ns:item:win:x"] {
            r.target = Target::Epic(app.into());
            assert!(!restore_with_index(&mut games, &r, |_| panic!()));
        }
        r.target = Target::Epic("studio:item:win".into());
        r.version = " ".into();
        assert!(!restore_with_index(&mut games, &r, |_| panic!()));
        assert!(games.is_empty());
        r.version = "1.2.3".into();
        let other = copy(temp.path(), "Repair/Other");
        restore_record(&mut games, &other);
        assert!(!restore_with_index(&mut games, &r, |_| panic!()));
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].sources[0].target, other.target);
    }

    #[test]
    fn published_install_survives_missing_clients_and_missing_license_list() {
        let temp = tempfile::tempdir().unwrap();
        let mut steam = copy(temp.path(), "Old Folder");
        steam.title = "Game Title".into();
        steam.index = "a".repeat(64);
        steam.transaction = "fixture".into();
        let mut games = Vec::new();
        let parsed: Record = serde_json::from_slice(&steam.encoded().unwrap()).unwrap();
        restore_record(&mut games, &parsed);
        restore_record(&mut games, &parsed);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].title, "Game Title");
        assert_eq!(games[0].uid, "steam:42");
        assert!(games[0].available(Some(Store::Steam), true));
        let mut epic = copy(temp.path(), "Epic Folder");
        epic.target = Target::Epic("qa:other:artifact".into());
        epic.title = steam.title.clone();
        restore_record(&mut games, &epic);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].sources.len(), 2);
        assert_eq!(games[0].sources[0].target, steam.target);
        assert!(games[0].available(Some(Store::Epic), true));
        assert_eq!(library::bytes(&games[0], '*'), 14);
    }

    #[test]
    fn old_records_use_directory_name_and_invalid_or_tombstoned_entries_stay_hidden() {
        let temp = tempfile::tempdir().unwrap();
        let mut old = copy(temp.path(), "Legacy Game");
        let bytes = old.encoded().unwrap();
        assert!(serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()
            .get("title")
            .is_none());
        let mut games = vec![];
        old.removed = true;
        restore_record(&mut games, &old);
        old.removed = false;
        old.entry.exe = r"..\foreign.exe".into();
        restore_record(&mut games, &old);
        old.entry.exe = "missing.exe".into();
        restore_record(&mut games, &old);
        assert!(games.is_empty());
        restore_record(&mut games, &serde_json::from_slice(&bytes).unwrap());
        assert_eq!(games[0].title, "Legacy Game");
    }

    fn manifest(root: &Path, folder: &str) {
        fs::write(root.join("steamapps/appmanifest_42.acf"), format!(
            "\"AppState\"\n{{\n\"appid\" \"42\"\n\"installdir\" \"{folder}\"\n\"StateFlags\" \"4\"\n\"buildid\" \"17\"\n}}"
        )).unwrap();
    }

    #[test]
    fn active_client_copy_wins_over_cached_import_only() {
        let temp = tempfile::tempdir().unwrap();
        let mut old = copy(temp.path(), "Old");
        let new = copy(temp.path(), "New");
        let mut source = Launch {
            target: new.target,
            dir: new.directory.clone(),
            bytes: 50,
        };
        assert!(!restore_source(&mut source, &old, false));
        assert_eq!(source.dir, new.directory);
        assert_eq!(source.bytes, 50);
        source.dir.clear();
        assert!(restore_source(&mut source, &old, false));
        assert_eq!(source.dir, old.directory);
        source.dir = new.directory;
        old.index = "inventory".into();
        old.transaction = "published".into();
        assert!(restore_source(&mut source, &old, false));
        assert_eq!(source.dir, old.directory);
        old.removed = true;
        old.retained_exe = old.executable_stamp();
        source.dir = temp.path().join(r"STEAMAPPS\.\common\\OLD");
        assert!(restore_source(&mut source, &old, false));
        assert!(source.dir.as_os_str().is_empty());
    }

    #[test]
    fn refresh_requires_a_matching_active_installation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let old = copy(root, "Old");
        let new = copy(root, "New");
        manifest(root, "Old");
        Import::plan(old.clone(), Some(1), None)
            .unwrap()
            .commit(root)
            .unwrap();
        let refresh = || Import::plan(new.clone(), Some(1), Some(&old)).unwrap();
        assert!(refresh().commit(root).is_err());
        assert_eq!(
            transaction::record(root, &old.target)
                .unwrap()
                .unwrap()
                .directory,
            old.directory
        );
        manifest(root, "New");
        refresh().commit(root).unwrap();
        assert_eq!(
            transaction::record(root, &new.target)
                .unwrap()
                .unwrap()
                .directory,
            new.directory
        );
        assert!(Import::plan(new.clone(), Some(1), Some(&new)).is_none());
        assert!(Import::plan(new, None, Some(&old)).is_none());
    }

    #[test]
    fn stale_scan_cannot_replace_a_tombstone_journal_or_newer_record() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let old = copy(root, "Old");
        let new = copy(root, "New");
        manifest(root, "New");
        let path = root.join("steam-42.json");
        let refresh = || Import::plan(new.clone(), Some(1), Some(&old)).unwrap();
        assert!(refresh().commit(root).is_err());
        let mut removed = old.clone();
        removed.removed = true;
        let mut managed = old.clone();
        managed.index = "inventory".into();
        managed.transaction = "published".into();
        for protected in [&removed, &managed] {
            assert!(Import::plan(new.clone(), Some(1), Some(protected)).is_none());
        }
        let mut newer = old.clone();
        newer.version = "18".into();
        for competing in [removed, managed, newer] {
            let pending = refresh();
            let bytes = competing.encoded().unwrap();
            fs::write(&path, &bytes).unwrap();
            assert!(pending.commit(root).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        fs::write(&path, old.encoded().unwrap()).unwrap();
        fs::write(root.join("steam-42.txn"), b"pending").unwrap();
        assert!(refresh().commit(root).is_err());
        assert_eq!(fs::read(path).unwrap(), old.encoded().unwrap());
    }
}
