//! A bare BuildPatch manifest identifies a local copy, not a catalog item.
//! Keep that distinction even when a title happens to match a store listing.
use super::*;

const MAX_PROBES: usize = 6;

#[derive(Default)]
pub(super) struct Candidates {
    files: Vec<(PathBuf, PathBuf)>,
    reserved: HashSet<String>,
    dirs: HashSet<String>,
}

fn artifact(app: &str) -> &str {
    app.rsplit(':').next().unwrap_or_default()
}

struct CopyHint {
    dir: PathBuf,
    manifest: PathBuf,
    digest: [u8; 32],
    exe: PathBuf,
    app: String,
    version: String,
}

impl CopyHint {
    fn read(dir: PathBuf, manifest: PathBuf, budget: &mut u64) -> Option<Self> {
        let hint = inspect(&manifest, budget)?;
        let app = &hint.artifact;
        if !(1..=128).contains(&app.len())
            || !app.as_bytes()[0].is_ascii_alphanumeric()
            || !app
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
            || !hint.present(&dir, None)
        {
            return None;
        }
        let app = app.clone();
        let digest = hint.digest;
        let (exe, version) = hint.into_metadata();
        if version.len() > 1024 || version.trim() != version || version.chars().any(char::is_control)
        {
            return None;
        }
        let exe = dir.join(crate::install::relative(&exe).ok()?);
        Some(Self {
            dir,
            manifest,
            digest,
            exe,
            app,
            version,
        })
    }

    fn name(&self) -> Option<&str> {
        let stem = self.exe.file_stem()?.to_str()?;
        // A manifest controls the executable's name. Do not copy arbitrary
        // strings from it into the UI, or present a generic launcher as a game.
        let key = normalize(stem);
        if !(2..=128).contains(&stem.chars().count())
            || !stem
                .chars()
                .all(|c| c.is_alphanumeric() || " ._-'’()".contains(c))
            || key.len() < 2
            || matches!(key.as_str(), "setup" | "launcher" | "uninstall" | "game")
        {
            return None;
        }
        Some(stem)
    }
}

impl Candidates {
    pub(super) fn push(&mut self, dir: PathBuf, file: PathBuf) {
        self.files.push((dir, file));
    }

    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub(super) fn reserve(&mut self, app: &str) {
        self.reserved.insert(artifact(app).to_ascii_lowercase());
    }

    pub(super) fn reserve_dir(&mut self, dir: &Path) {
        self.dirs.insert(path_key(dir));
    }

    pub(super) fn reserve_client(&mut self, row: &Value) {
        if let Some(app) = row["AppName"].as_str() {
            self.reserve(app);
        }
        if let Some(dir) = row["InstallLocation"].as_str() {
            self.reserve_dir(Path::new(dir));
        }
    }

    pub(super) fn reserve_launcher(&mut self, base: &Path) -> Option<()> {
        let dir = base.join("UnrealEngineLauncher");
        let path = dir.join("LauncherInstalled.dat");
        if !path.try_exists().ok()? {
            return Some(());
        }
        if !discovery::local_dir(&dir) {
            return None;
        }
        let raw = bytes(&path, stamp(&path, 4 * 1024 * 1024)?)?;
        let data: Value =
            serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw)).ok()?;
        for row in data["InstallationList"].as_array()? {
            self.reserve_client(row);
        }
        Some(())
    }

    pub(super) fn apply(
        mut self,
        report: &mut Report,
        licenses: &Library,
        modified: &mut BTreeSet<usize>,
        budget: &mut u64,
        sizes: &mut discovery::SizeBudget,
    ) {
        let mut ignored_files = HashSet::new();
        for target in &report.prefs.ignored_installs {
            match target {
                Target::Epic(app) => self.reserve(app),
                Target::File(path) => {
                    ignored_files.insert(path_key(path));
                }
                _ => {}
            }
        }
        // Require uniqueness both on disk and across the connected catalogs.
        // Even a second, differently qualified product must prevent promotion.
        let mut slots = HashMap::new();
        for (i, game) in report.games.iter().enumerate() {
            for (slot, source) in game.sources.iter().enumerate() {
                let Target::Epic(app) = &source.target else {
                    continue;
                };
                if source.dir.is_absolute() {
                    self.reserve_dir(&source.dir);
                }
                slots
                    .entry(artifact(app).to_ascii_lowercase())
                    .and_modify(|v| *v = None)
                    .or_insert(source.dir.as_os_str().is_empty().then_some((i, slot)));
            }
        }
        let mut items = HashMap::new();
        for item in &licenses.games {
            items
                .entry(artifact(&item.app).to_ascii_lowercase())
                .and_modify(|v| *v = None)
                .or_insert(Some(item));
        }
        let mut copies = BTreeMap::new();
        for (dir, file) in self.files {
            if self.dirs.contains(&path_key(&dir)) {
                continue;
            }
            let Some(copy) = CopyHint::read(dir, file, budget) else {
                continue;
            };
            copies
                .entry(copy.app.to_ascii_lowercase())
                .and_modify(|v| *v = None)
                .or_insert(Some(copy));
        }
        if copies.is_empty() {
            return;
        }
        // A publisher may use an internal name in BuildPatch. Only propose
        // verification for an unambiguous build with no direct copy. The
        // consumer must obtain the actual manifest hash from the owner.
        let mut builds = HashMap::new();
        for (id, item) in &items {
            let (Some(item), Some(Some((i, slot)))) = (item, slots.get(id).copied()) else {
                continue;
            };
            let g = &report.games[i];
            if item.version.is_empty()
                || epic_item(&item.app).is_none()
                || self.reserved.contains(id)
                || copies.contains_key(id)
                || !g.owned
                || report.prefs.hidden.contains(&g.uid)
                || report.prefs.private.contains(&g.uid)
                || !matches!(&g.sources[slot].target, Target::Epic(app) if app == &item.app)
            {
                continue;
            }
            builds
                .entry(item.version.as_str())
                .and_modify(|v| *v = None)
                .or_insert(Some((i, item.app.as_str())));
        }
        let mut probes = BTreeMap::new();
        for (id, candidate) in copies {
            let Some(copy) = candidate else { continue };
            if self.reserved.contains(&id) || ignored_files.contains(&path_key(&copy.exe)) {
                continue;
            }
            match (items.get(&id).copied(), slots.get(&id).copied()) {
                (Some(Some(item)), Some(Some((i, slot)))) => {
                    let Some(name) = copy.name() else { continue };
                    let g = &mut report.games[i];
                    if epic_item(&item.app).is_none()
                        || artifact(&item.app) != copy.app
                        || item.version != copy.version
                        || !g.owned
                        || !g.matches_name(name)
                        || g.sources[slot].target != Target::Epic(item.app.clone())
                    {
                        continue;
                    }
                    g.sources[slot].bytes = sizes.measure(&copy.dir).unwrap_or_default();
                    g.sources[slot].dir = copy.dir;
                    modified.insert(i);
                }
                (None, None) => {
                    let Some(folder) = copy.dir.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if let Some(Some((i, app))) = builds.get(copy.version.as_str()).copied() {
                        let g = &report.games[i];
                        if g.matches_name(folder) || copy.name().is_some_and(|s| g.matches_name(s))
                        {
                            // Two possible directories for one tile are ambiguous,
                            // even if the manifests use different internal names.
                            probes
                                .entry(i)
                                .and_modify(|v| *v = None)
                                .or_insert_with(|| {
                                    Some(EpicProbe {
                                        app: app.to_owned(),
                                        version: copy.version,
                                        dir: copy.dir,
                                        manifest: copy.manifest,
                                        digest: copy.digest,
                                        uid: g.uid.clone(),
                                        bytes: 0,
                                    })
                                });
                            continue;
                        }
                    }
                    let Some(name) = copy.name() else { continue };
                    if normalize(folder) != normalize(name) {
                        continue;
                    }
                    // Reuse only an empty catalog tile for its display spelling
                    // and artwork. Never attach by name to an account source.
                    let mut matches = report
                        .games
                        .iter()
                        .enumerate()
                        .filter(|(_, g)| g.store == Store::Epic && g.matches_name(name));
                    let i = match (matches.next(), matches.next()) {
                        (Some((i, g)), None)
                            if !g.owned && g.sources.is_empty() && g.uid == g.key => i,
                        (None, None) => append_game(
                            &mut report.games,
                            0,
                            name,
                            Store::Epic,
                            format!("epic:{}", copy.app),
                        ),
                        _ => continue,
                    };
                    attach(
                        &mut report.games[i],
                        Launch {
                            // No colons: epic_item() cannot turn this into a grant.
                            target: Target::Epic(copy.app),
                            bytes: sizes.measure(&copy.dir).unwrap_or_default(),
                            dir: copy.dir,
                        },
                    );
                }
                _ => {}
            }
        }
        for mut probe in probes.into_values().flatten() {
            if report.epic_probes.len() >= MAX_PROBES {
                break;
            }
            if !report.epic_probes.iter().any(|p| p.uid == probe.uid) {
                probe.bytes = sizes.measure(&probe.dir).unwrap_or_default();
                report.epic_probes.push(probe);
            }
        }
    }
}
