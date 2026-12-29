//! EGL v2 may not produce a .mancpn. Retain a directory hint only for
//! an exact catalog ID that was present in the user's own library.
use super::*;

const LIMIT: u64 = 1024 * 1024;
type Index = BTreeMap<String, Pin>;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Pin {
    pub dir: PathBuf,
    id: (u32, u64),
    guid: String,
    pub version: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_digest: Option<[u8; 32]>,
}

impl Pin {
    fn new(
        app: &str,
        dir: PathBuf,
        version: String,
        executable: &str,
        size: u64,
        budget: &mut u64,
    ) -> Option<Self> {
        if version.is_empty() || version.len() > 1024 {
            return None;
        }
        let id = folder_id(&dir.join(".egstore"))?;
        let (key, path) = sidecar(&dir)?;
        let (_, artifact) = app.rsplit_once(':')?;
        if key.is_some_and(|k| k != app) {
            return None;
        }
        let hint = inspect(&path, budget)?;
        // The build's internal name may differ from the store artifact.
        // Accept an alias only from the complete v2 record for this exact
        // licensed product, version and executable. Pin these manifest bytes,
        // never the alias itself or any launcher arguments.
        let alias_digest = if hint.artifact == artifact {
            None
        } else {
            if !hint.matches_executable(executable) {
                return None;
            }
            Some(hint.digest)
        };
        if !hint.present(&dir, Some(&version)) {
            return None;
        }
        let guid = path.file_stem()?.to_str()?.into();
        Some(Self {
            dir,
            id,
            guid,
            alias_digest,
            version,
            size,
        })
    }
    pub(super) fn check_at(&self, app: &str, dir: &Path) -> Option<PathBuf> {
        if folder_id(&dir.join(".egstore"))? != self.id {
            return None;
        }
        let (key, path) = sidecar(dir)?;
        if key.is_some_and(|k| k != app) || !path.file_stem()?.eq_ignore_ascii_case(&self.guid) {
            return None;
        }
        Some(path)
    }

    // A reconnected volume can receive a different drive letter. Probe the
    // original suffix only. A copy with the same manifest is not this folder.
    pub(super) fn locate(
        &self,
        app: &str,
        disks: &[&Path],
        remaining: &mut usize,
    ) -> Option<(PathBuf, PathBuf)> {
        use std::path::{Component, Prefix};
        if let Some(file) = self.check_at(app, &self.dir) {
            return Some((self.dir.clone(), file));
        }
        let mut parts = self.dir.components();
        let (Some(Component::Prefix(prefix)), Some(Component::RootDir)) =
            (parts.next(), parts.next())
        else {
            return None;
        };
        let tail = parts.as_path();
        if !matches!(prefix.kind(), Prefix::Disk(_))
            || tail.as_os_str().is_empty()
            || !tail.components().all(|c| matches!(c, Component::Normal(_)))
        {
            return None;
        }
        for disk in disks {
            let dir = disk.join(tail);
            if same_installation_dir(&self.dir, &dir) {
                continue;
            }
            *remaining = remaining.checked_sub(1)?;
            if let Some(file) = self.check_at(app, &dir) {
                return Some((dir, file));
            }
        }
        None
    }
}

pub(super) fn history(path: &Path) -> Option<Index> {
    if !crate::install::is_local_folder(path.parent()?) {
        return None;
    }
    let data = bytes(path, stamp(path, LIMIT)?)?;
    serde_json::from_slice::<Index>(&data)
        .ok()
        .filter(|map| map.len() <= 1024)
}

// Explicit incomplete/removal rows override the saved copy. Offline disks
// remain indexed, but only a current, independently verified folder can show.
pub(super) fn current(
    paths: &Sources,
    owned: &HashSet<&str>,
    sizes: &HashMap<&str, (&Path, u64)>,
    index: Option<&Path>,
    budget: &mut u64,
    in_use: &mut HashSet<String>,
) -> Option<(HashSet<String>, Index)> {
    let mut previous = index.and_then(history).unwrap_or_default();
    let mut blocked = HashSet::new();
    let log = paths.epic.join("installations.jsonl");
    if !log.try_exists().ok()? {
        return Some((blocked, previous));
    }
    let meta = log.symlink_metadata().ok()?;
    if !crate::install::is_local_folder(&paths.epic)
        || !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return None;
    }
    let data = client_metadata(&log, 64 * 1024 * 1024).ok()?;
    let mut changes = BTreeMap::new();
    let mut changed = false;
    for row in installation_rows(&data).rev() {
        let (app, row) = row.ok()?;
        if !blocked.insert(app.clone()) {
            continue;
        }
        if let Some(dir) = row["dir"].as_str().map(Path::new).filter(|p| p.is_absolute()) {
            in_use.insert(path_key(dir));
        }
        if index.is_none() {
            continue;
        }
        if row["complete"] != true {
            changes.insert(app, None);
            continue;
        }
        let dir = PathBuf::from(text(&row["dir"]));
        let version = text(&row["version"]);
        let size = sizes
            .get(app.as_str())
            .filter(|(path, _)| same_installation_dir(path, &dir))
            .map_or(0, |(_, n)| *n);
        let mut same_revision = previous
            .get_mut(&app)
            .filter(|p| same_installation_dir(&p.dir, &dir) && p.version == version);
        if let Some(pin) = same_revision.as_deref_mut() {
            if pin.check_at(&app, &dir).is_some() {
                if size != 0 && size != pin.size {
                    pin.size = size;
                    changed = true;
                }
                continue;
            }
        }
        let pin = if owned.contains(app.as_str()) {
            Pin::new(
                &app,
                dir,
                version.into(),
                text(&row["launchExecutable"]),
                size,
                budget,
            )
        } else {
            None
        };
        // An unplugged volume or an in-progress update is not a removal.
        // Never show an unavailable hint; preserve it for a later recheck.
        if pin.is_none() && same_revision.is_some() {
            continue;
        }
        changes.insert(app, pin);
    }
    for (app, pin) in changes {
        match pin {
            Some(pin) => {
                previous.insert(app, pin);
                changed = true;
            }
            None => {
                changed |= previous.remove(&app).is_some();
            }
        }
    }
    if let Some(path) = index.filter(|_| changed && previous.len() <= 1024) {
        if let Ok(data) = serde_json::to_vec(&previous) {
            if data.len() as u64 <= LIMIT {
                let _ = crate::install::write_metadata(path, &data);
            }
        }
    }
    previous.retain(|app, _| !blocked.contains(app));
    Some((blocked, previous))
}
