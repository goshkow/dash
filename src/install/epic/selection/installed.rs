//! A component change is a transition from one DASH installation, not a
//! request to replace whatever happens to be in the directory later.
use super::*;

#[cfg(test)]
mod tests;

const VERIFY: &str = "Сначала проверьте файлы игры в DASH";
const EXTERNAL: &str =
    "В Epic Games осталась неполная или противоречивая запись установки. Проверьте папку игры";
const INCOMPATIBLE: &str =
    "Установленные файлы не совпадают с группами компонентов DASH. Текущий состав игры сохранён";
const UNAVAILABLE: &str = "В текущей версии игры нет доступных дополнительных компонентов";

// No InstallTags is different from an explicit [] (all packages). Use only
// files assigned exclusively to a known group in the authenticated manifest.
// A shared file cannot identify which optional pack the player installed.
// File hashes are still verified in the download plan before any reuse.
pub(super) fn recover_groups(dir: &Path, m: &DownloadManifest, masks: &[u32]) -> Result<u32> {
    storage::check_root(dir)?;
    let mut present = 0u32;
    let mut available = 0u32;
    for (file, &mask) in m.file_manifest_list.iter().zip(masks) {
        available |= mask;
        if !mask.is_power_of_two() || present & mask != 0 {
            continue;
        }
        let path = checked(dir, &relative(&file.filename)?)?;
        match fs::symlink_metadata(path) {
            Ok(meta)
                if meta.is_file()
                    && meta.len() > 0
                    && u64::try_from(file.size()) == Ok(meta.len()) =>
            {
                present |= mask
            }
            Ok(file) if file.is_file() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(DISK_ERROR),
        }
    }
    if present & EPIC != 0 {
        present |= HIGH;
    }
    Ok(available & !present)
}

impl Baseline {
    pub(super) fn valid(&self, app: &str) -> bool {
        let fingerprint = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        supports_components(app)
            && allowed(app, self.excluded)
            && self.bytes != 0
            && fingerprint(&self.index)
            && self
                .external
                .as_ref()
                .is_none_or(|stamp| fingerprint(stamp))
            && self
                .imported
                .as_ref()
                .is_none_or(|old| fingerprint(&old.build) && fingerprint(&old.selection))
            && self.transaction.len() <= 64
            && self
                .transaction
                .split_once('-')
                .is_some_and(|(pid, timestamp)| {
                    !pid.is_empty()
                        && !timestamp.is_empty()
                        && pid
                            .bytes()
                            .chain(timestamp.bytes())
                            .all(|b| b.is_ascii_hexdigit())
                })
    }

    pub(super) fn initial(&self, available: u32) -> u32 {
        let excluded = self.excluded & available;
        if excluded & HIGH != 0 {
            excluded | (available & EPIC)
        } else {
            excluded
        }
    }

    fn from_record(app: &str, dir: &Path, r: Option<&Record>, external: bool) -> Result<Self> {
        if external {
            return Err(EXTERNAL);
        }
        let r = r.ok_or(VERIFY)?;
        if r.removed
            || r.directory != dir
            || !matches!(&r.target, Target::Epic(key) if key == app)
            || r.version.trim().is_empty()
        {
            return Err(VERIFY);
        }
        let saved = Packages::resolve(app, dir, Some(r), None)?;
        let (excluded, imported) = if saved.requested.is_empty() {
            (saved.excluded.unwrap_or_default(), None)
        } else {
            // Propose the groups corresponding to the previously verified
            // tags. Snapshot::select must prove the exact file set, including
            // unknown, shared and required files, before showing the picker.
            let name = app.rsplit(':').next().unwrap_or_default();
            let selected = saved
                .confirmed
                .iter()
                .fold(0, |mask, t| mask | group(name, t));
            let selection = serde_json::to_string(&saved).map_err(|_| VERIFY)?;
            (
                groups(app) & !selected,
                Some(Imported {
                    build: resume::fingerprint(&r.version),
                    selection: resume::fingerprint(&selection),
                }),
            )
        };
        let baseline = Self {
            transaction: r.transaction.clone(),
            index: r.index.clone(),
            excluded,
            bytes: r.bytes,
            external: None,
            imported,
        };
        if !baseline.valid(app) || r.epic_packages.excluded == Some(0) {
            return Err(VERIFY);
        }
        Ok(baseline)
    }

    fn with_source(
        app: &str,
        dir: &Path,
        record: Option<&Record>,
        found: &library::EpicInstall,
    ) -> Result<Self> {
        let pinned = record.and_then(|r| r.epic_packages.external.as_ref());
        let source = ownership::source(app, dir, found);
        let inherited =
            pinned.is_some() || record.is_some_and(|r| !r.epic_packages.requested.is_empty());
        // Before the first change require a receipt from a full verification
        // of this very installation. A modified EGL record invalidates both
        // the picker and an already queued edit, even for the same version.
        if source.is_some() && source.as_ref() != pinned {
            return Err(VERIFY);
        }
        let blocked = source.is_none()
            && (found.blocks_change(inherited)
                || (pinned.is_some() && matches!(found, library::EpicInstall::Elsewhere)));
        let mut baseline = Self::from_record(app, dir, record, blocked)?;
        baseline.external = source;
        Ok(baseline)
    }

    fn read(app: &str, dir: &Path) -> Result<(Self, storage::Inventory, Packages)> {
        storage::check_root(dir)?;
        if !dir.is_dir() {
            return Err(VERIFY);
        }
        let r = transaction::record(&registry(), &Target::Epic(app.into()))?;
        let found = library::epic_installation(app, dir)?;
        let baseline = Self::with_source(app, dir, r.as_ref(), &found)?;
        let r = r.ok_or(VERIFY)?;
        // The digest covers target, directory, build version and all file
        // entries. Recheck it even if the record itself has not changed.
        let inventory = storage::read_index(&r)?;
        let exe = r.entry.validate()?;
        if !inventory
            .keys()
            .any(|path| path.as_os_str().eq_ignore_ascii_case(exe.as_os_str()))
        {
            return Err(VERIFY);
        }
        Ok((baseline, inventory, r.epic_packages))
    }

    pub(in crate::install::epic) fn check(&self, app: &str, dir: &Path) -> Result<()> {
        self.checked_packages(app, dir).map(drop)
    }

    pub(super) fn checked_packages(&self, app: &str, dir: &Path) -> Result<Packages> {
        // At commit our own journal is already pending. Only the initial
        // picker should require the complete absence of a journal.
        let (current, _, saved) = Self::read(app, dir)?;
        (self == &current).then_some(saved).ok_or(CHANGED)
    }
}

pub(in crate::install::epic) struct Snapshot {
    before: Baseline,
    pub(super) packages: Packages,
    indexed: BTreeMap<String, Option<(u64, String)>>,
}

// Both paths have already passed relative(), which normalizes separators.
// Match the key used by storage::retired even across case-only renames.
fn windows_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

impl Snapshot {
    fn read(app: &str, dir: &Path) -> Result<Self> {
        transaction::ready(&Target::Epic(app.into()))?;
        let (before, inventory, packages) = Baseline::read(app, dir)?;
        let mut snapshot = Self::inspect(dir, before, inventory)?;
        snapshot.packages = packages;
        Ok(snapshot)
    }

    fn inspect(dir: &Path, before: Baseline, inventory: storage::Inventory) -> Result<Self> {
        let mut indexed = BTreeMap::new();
        let mut total = 0u64;
        for (path, (bytes, hash)) in inventory {
            let rel = relative(path.to_str().ok_or(VERIFY)?)?;
            if rel != path || hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(VERIFY);
            }
            total = total.checked_add(bytes).ok_or(VERIFY)?;
            // This estimate is intentionally cheap. New files are staged
            // beside existing ones; bytes to be retired are not free yet.
            let file = checked(dir, &rel)?;
            let present = match fs::symlink_metadata(file) {
                Ok(m) if m.is_file() && m.len() == bytes => Some((bytes, hash)),
                Ok(_) => None,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(_) => return Err(DISK_ERROR),
            };
            if indexed.insert(windows_key(&rel), present).is_some() {
                return Err(VERIFY);
            }
        }
        if total != before.bytes {
            return Err(VERIFY);
        }
        Ok(Self {
            before,
            indexed,
            packages: Packages::default(),
        })
    }

    pub(super) fn select(
        &self,
        dir: &Path,
        c: &mut Components,
        m: &DownloadManifest,
        masks: &[u32],
        retained: &mut [bool],
    ) -> Result<()> {
        if c.available == 0 {
            return Err(UNAVAILABLE);
        }
        let initial = self.before.initial(c.available);
        let converting = self.before.imported.is_some();
        if self
            .before
            .imported
            .as_ref()
            .is_some_and(|old| old.build != resume::fingerprint(&m.build_version_string))
        {
            return Err(VERIFY);
        }
        let mut matched = 0;
        let stage = transaction::stage(dir, &Target::Epic(c.choice.app.clone()))?;
        let has_stage = stage.try_exists().map_err(|_| DISK_ERROR)?;
        // checked_size already rejects duplicate Windows paths in this manifest.
        for (i, (&mask, f)) in masks.iter().zip(&m.file_manifest_list).enumerate() {
            let path = relative(&f.filename)?;
            let bytes = u64::try_from(f.size()).map_err(|_| VERIFY)?;
            let indexed = self.indexed.get(&windows_key(&path));
            if converting && (mask == 0 || mask & !initial != 0) != indexed.is_some() {
                return Err(INCOMPATIBLE);
            }
            if let Some(Some((size, hash))) = indexed {
                if *size == bytes && hash.eq_ignore_ascii_case(&f.file_hash) {
                    retained[i] = true;
                    matched += 1;
                    let reuse = c.reusable.entry(mask).or_default();
                    *reuse = reuse.checked_add(bytes).ok_or(VERIFY)?;
                    continue;
                }
            }
            if converting && indexed.is_some() {
                return Err(VERIFY);
            }
            if has_stage {
                if let Some(partial) = partial_file(&checked(&stage, &path)?, false)? {
                    let length = partial.metadata().map_err(|_| DISK_ERROR)?.len();
                    let saved = c.staged.entry(mask).or_default();
                    *saved = saved.checked_add(bytes.min(length)).ok_or(VERIFY)?;
                }
            }
        }
        if converting && matched != self.indexed.len() {
            return Err(VERIFY);
        }
        c.choice.before = Some(self.before.clone());
        c.choice.excluded = initial;
        Ok(())
    }
}

pub(crate) async fn installed_components(
    mut api: EpicGames,
    app: &str,
    dir: &Path,
) -> Result<Components> {
    let key = app.to_owned();
    let root = dir.to_owned();
    let snapshot = tokio::task::spawn_blocking(move || Snapshot::read(&key, &root))
        .await
        .map_err(|_| DISK_ERROR)??;
    let mode = Mode::Installed(app, dir, &snapshot);
    game_manifest(&mut api, app, mode)
        .await?
        .components
        .ok_or(CHANGED)
}
