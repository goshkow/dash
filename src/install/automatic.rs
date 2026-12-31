//! Background updates use a verified DASH install and an unambiguous owner.
//! Each job is bound to the exact install revision that the scan inspected.
use super::*;
use crate::agreements::Gate;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePolicy {
    #[default]
    Manual,
    Favorites,
    All,
}
impl UpdatePolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Вручную",
            Self::Favorites => "Избранные",
            Self::All => "Все игры",
        }
    }
    pub fn includes(self, favorite: bool) -> bool {
        self == Self::All || (self == Self::Favorites && favorite)
    }
}

#[derive(Clone)]
pub(super) struct Offer {
    pub target: Target,
    pub directory: PathBuf,
    pub profile: u64,
    pub owner: u64,
    pub identity: String,
    pub before: String,
    pub after: String,
    pub transaction: String,
    pub external: Option<External>,
    pub scanned: Instant,
}
const CHANGED: &str = "Версия игры изменилась. Проверьте обновления ещё раз";

#[derive(Clone, PartialEq, Eq)]
pub(super) enum External {
    Version(String),
    EpicVerified,
    EpicRemoved,
    EpicConflict,
}

fn external_version(target: &Target, dir: &Path) -> Option<String> {
    match target {
        Target::Steam(id) => library::installed_build(dir, *id),
        Target::Epic(app) => epic::local_entry(app, dir).map(|p| p.1),
        _ => None,
    }
}

// Read the launcher metadata only on the scan and installation workers.
// The UI queues a snapshot bound to the exact DASH transaction.
pub(super) fn scan_external(rec: &Record) -> Option<External> {
    if let Target::Epic(app) = &rec.target {
        use library::EpicInstall;
        let found = library::epic_installation(app, &rec.directory);
        // Only one snapshot of EGL per check. A returning .item must not
        // restore old component hints based on a matching version string alone.
        return match found {
            Ok(EpicInstall::Current { .. })
                if rec.removed || rec.index.is_empty() || rec.transaction.is_empty() =>
            {
                Some(External::EpicConflict)
            }
            Ok(source @ EpicInstall::Current { .. }) => Some(
                if rec
                    .epic_packages
                    .verified_external(app, &rec.directory, &source)
                {
                    External::EpicVerified
                } else {
                    External::EpicConflict
                },
            ),
            Ok(EpicInstall::Elsewhere) if rec.epic_packages.has_external() => {
                Some(External::EpicConflict)
            }
            Ok(EpicInstall::Missing | EpicInstall::Elsewhere) => Some(External::EpicRemoved),
            Ok(EpicInstall::Located(version)) if !rec.epic_packages.has_external() => {
                Some(External::Version(version))
            }
            _ => Some(External::EpicConflict),
        };
    }
    external_version(&rec.target, &rec.directory).map(External::Version)
}

fn newer(target: &Target, old: &str, new: &str) -> bool {
    if old.is_empty() || new.is_empty() || new == old {
        return false;
    }
    match target {
        Target::Steam(_) => {
            matches!((old.parse::<u64>(),new.parse::<u64>()), (Ok(a), Ok(b)) if a>0 && a<b)
        }
        Target::Epic(_) => true, // EGS version labels are opaque.
        _ => false,
    }
}

pub(super) fn suppression(identity: &str, dir: &Path, transaction: &str, version: &str) -> String {
    resume::fingerprint(&format!(
        "{}\0{}\0{}\0{}",
        identity,
        dir.display(),
        transaction,
        version
    ))
}

fn consistent(target: &Target, installed: &str, external: Option<&External>) -> bool {
    match (target, external) {
        (_, None) => true,
        (Target::Epic(_), Some(External::EpicVerified | External::EpicRemoved)) => true,
        (Target::Epic(_), Some(External::Version(v))) => v == installed,
        (Target::Steam(_), Some(External::Version(v))) => {
            matches!((v.parse::<u64>(),installed.parse::<u64>()),(Ok(other),Ok(local)) if other>0 && other<=local)
        }
        _ => false,
    }
}
impl Offer {
    pub(super) fn token(&self) -> String {
        suppression(
            &self.identity,
            &self.directory,
            &self.transaction,
            &self.after,
        )
    }
    fn accepts(&self, rec: &Record, actual: &str, external: Option<External>) -> bool {
        rec.target == self.target
            && rec.directory == self.directory
            && !rec.removed
            && !rec.index.is_empty()
            && !self.transaction.is_empty()
            && rec.transaction == self.transaction
            && rec.version == self.before
            && self.after == actual
            && newer(&self.target, &self.before, actual)
            && self.external == external
            && consistent(&self.target, &self.before, external.as_ref())
    }

    fn prepare(self, root: &Path, mut row: Transfer, gate: Gate) -> Result<Job> {
        // A scheduled update may outlive a disk move, restore, or manual update.
        let record = transaction::record(root, &self.target)?.ok_or(CHANGED)?;
        if row.phase != Phase::Update
            || row.target != self.target
            || !self.directory.is_dir()
            || !self.accepts(&record, &self.after, self.external.clone())
        {
            return Err(CHANGED);
        }
        let receipt = resume::Receipt::new_update(
            root,
            &self.identity,
            &self.target,
            &self.directory,
            &self.after,
            gate,
        )?;
        row.native_update = true;
        row.phase = if receipt.needs_review() {
            Phase::Paused
        } else {
            Phase::Queued
        };
        Ok(Job {
            owner: self.owner,
            receipt: Some(receipt),
            row,
            dir: self.directory.clone(),
            stop: Arc::default(),
            cancel: false,
            operation: Operation::Install,
            resume: false,
            run_now: false,
            play_during_session: false,
            move_files: Default::default(),
            background: Some(self),
        })
    }

    fn safe_to_update(&self, app: &Launcher) -> bool {
        let rt = &app.rt;
        if self.profile == 0
            || rt.identity(self.owner).as_ref() != Some(&self.identity)
            || rt.installs.external_writer(&self.target)
        {
            return false;
        }
        let Some(g) = app.games.iter().find(|g| {
            g.sources
                .iter()
                .any(|s| s.target == self.target && s.dir == self.directory)
        }) else {
            return false;
        };
        if app.game_files_in_use(g, &self.target, &self.directory)
            || g.sources
                .iter()
                .any(|s| s.target == self.target && s.dir == self.directory && app.needs_repair(s))
        {
            return false;
        }
        // A running job follows its owner. Only its originating profile can
        // withdraw the update via visibility, favorites or update settings.
        if self.profile == rt.profile_key
            && self.profile == rt.selected_profile_key()
            && (rt.prefs.disable_update_scan
                || rt.prefs.manual_updates.contains(&key(&self.target))
                || !app.public_game(g)
                || !rt.prefs.game_updates.includes(g.favorite))
        {
            return false;
        }
        !app.games.iter().flat_map(|g| &g.sources).any(|s| {
            s.target != self.target && s.dir.is_absolute() && overlaps(&s.dir, &self.directory)
        })
    }

    pub(super) fn ready(&self, app: &Launcher) -> bool {
        let rt = &app.rt;
        !rt.loading
            && rt.installs.tracker_ready
            && !rt.installs.restoring
            && !(rt.installs.checking && matches!(self.target, Target::Steam(_)))
            && rt.installs.restored.contains(&self.owner)
            && self.scanned.elapsed() < UPDATE_INTERVAL
            && self.profile == rt.profile_key
            && self.profile == rt.selected_profile_key()
            && rt.update_owner(&self.target) == Some(self.owner)
            && self.safe_to_update(app)
            && app.confirmed_version(&self.target, self.owner).as_ref() == Some(&self.after)
            && rt
                .prefs
                .skipped_builds
                .get(&key(&self.target))
                .is_none_or(|v| *v != self.token())
    }
}

pub(super) fn overlaps(a: &Path, b: &Path) -> bool {
    let a = PathBuf::from(a.to_string_lossy().to_lowercase());
    let b = PathBuf::from(b.to_string_lossy().to_lowercase());
    a.starts_with(&b) || b.starts_with(&a)
}

// The authenticated manifest may lag behind the public update feed.
// Never acknowledge an unchanged build as the update the player requested.
fn check_steam_build(
    actual: &str,
    requested: Option<u64>,
    installed: Option<&str>,
    external: Option<&str>,
) -> Result<()> {
    let build = actual
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or(CHANGED)?;
    if requested.is_some_and(|min| build < min)
        || [installed, external]
            .into_iter()
            .flatten()
            .filter_map(|s| s.parse::<u64>().ok())
            .any(|n| n > build)
    {
        return Err(CHANGED);
    }
    Ok(())
}

impl Install {
    pub(super) fn check_offer(&self, actual: &str) -> Result<()> {
        self.progress.check()?;
        let Some(offer) = &self.background else {
            if matches!(self.target, Target::Steam(_)) {
                let current = transaction::record(&registry(), &self.target)?
                    .filter(|r| !r.removed && r.directory == self.dir);
                // Allow explicit user-initiated verify/repair to proceed even after
                // a publisher rollback or beta downgrade (when steam_floor is None
                // and !self.automatic).
                if self.automatic || self.steam_floor.is_some() {
                    check_steam_build(
                        actual,
                        self.steam_floor,
                        current.as_ref().map(|r| r.version.as_str()),
                        external_version(&self.target, &self.dir).as_deref(),
                    )?;
                }
            }
            return Ok(());
        };
        let rec = Record::load(&self.target).ok_or(CHANGED)?;
        if self.dir != offer.directory
            || rec.directory != self.dir
            || !offer.accepts(&rec, actual, scan_external(&rec))
        {
            return Err(CHANGED);
        }
        Ok(())
    }
}

impl Queue {
    fn next_offer(&self, waiting_for_steam: bool, ready: impl Fn(&Offer) -> bool) -> Option<usize> {
        self.offers.iter().position(|o| {
            (!waiting_for_steam || matches!(o.target, Target::Epic(_)))
                && !self.contains(&o.target)
                && ready(o)
        })
    }
}

impl Launcher {
    pub(crate) fn needs_update_check(&self, i: usize) -> bool {
        self.games
            .get(i)
            .and_then(|g| g.sources.first())
            .is_some_and(|s| self.rt.installs.unverified.contains(&s.target))
    }

    pub(crate) fn update_setting(&self, i: usize) -> Option<(u64, String)> {
        use std::hash::{Hash, Hasher};
        let g = self.games.get(i)?;
        let s = g.sources.first()?;
        let key = key(&s.target);
        if key.is_empty()
            || !s.dir.is_absolute()
            || !self.public_game(g)
            || !self.rt.prefs.game_updates.includes(g.favorite)
        {
            return None;
        }
        let mut h = std::hash::DefaultHasher::new();
        (&g.uid, &s.target, &s.dir, self.rt.profile_key).hash(&mut h);
        Some((h.finish(), key))
    }

    pub(crate) fn requested_version(
        &self,
        target: &Target,
        dir: &Path,
        owner: u64,
    ) -> Option<String> {
        let version = self.confirmed_version(target, owner);
        let Target::Steam(id) = target else {
            return version;
        };
        let observed = self
            .rt
            .installs
            .steam_updates
            .get(id)
            .filter(|(root, _)| root == dir)
            .map(|(_, build)| *build);
        observed
            .max(version.and_then(|v| v.parse().ok()))
            .map(|n| n.to_string())
    }

    pub(super) fn confirmed_version(&self, target: &Target, owner: u64) -> Option<String> {
        match target {
            Target::Steam(id) => {
                let s = self
                    .rt
                    .all_steam()
                    .find(|s| s.generation == owner && s.grant_catalog_ready())?;
                Some(
                    s.games
                        .as_ref()?
                        .iter()
                        .find(|g| g.appid == *id)?
                        .public_build_id?
                        .to_string(),
                )
            }
            Target::Epic(id) => {
                let e = self.rt.all_epic().find(|e| {
                    e.generation == owner
                        && !e.id.is_empty()
                        && !e.busy
                        && e.latest_catalog
                            .is_some_and(|stamp| stamp.elapsed() < UPDATE_INTERVAL)
                })?;
                let lib = e.library.as_ref()?;
                if lib.id != e.id
                    || e.session.as_ref()?.user_details().account_id.as_deref()
                        != Some(e.id.as_str())
                {
                    return None;
                }
                let version = &lib.games.iter().find(|g| g.app == *id)?.version;
                (!version.is_empty()).then(|| version.clone())
            }
            _ => None,
        }
    }

    fn recheck_running_update(&mut self) {
        let job = &self.rt.installs.jobs[0];
        if job.background.as_ref().is_some_and(|o| {
            !o.safe_to_update(self)
                || !self.rt.owners(&o.target).contains(&o.owner)
                || self
                    .confirmed_version(&o.target, o.owner)
                    .is_some_and(|v| v != o.after)
        }) {
            let j = &mut self.rt.installs.jobs[0];
            j.resume = false;
            j.stop.store(true, Ordering::Release);
        }
    }

    pub(super) fn queue_background_update(&mut self, cx: &mut Cx) {
        if cfg!(any(test, feature = "previews")) || self.demo {
            return;
        }
        let queue = &self.rt.installs;
        if queue.running {
            self.recheck_running_update();
            return;
        }
        if self.rt.prefs.game_updates == UpdatePolicy::Manual
            || self.rt.loading
            || queue.offers.is_empty()
            || queue.hold.outside
            || queue.hold.playing.is_some()
            || queue.jobs.iter().any(|j| j.row.phase != Phase::Paused)
        {
            return;
        }
        let Some(mut n) = queue.next_offer(false, |o| o.ready(self)) else {
            return;
        };
        // Keep the offer in place until the scoped lookup has completed. In
        // particular, don't create an executable receipt while offline.
        let offer = &queue.offers[n];
        let gate = if let Target::Steam(app) = offer.target {
            let (dir, owner) = (offer.directory.clone(), offer.owner);
            if let Some(gate) = self.update_agreements(app, &dir, owner, cx) {
                gate
            } else {
                // Leave Steam pending. A slow agreement lookup must not
                // starve an independent, already authorized Epic update.
                let Some(epic) = self.rt.installs.next_offer(true, |o| o.ready(self)) else {
                    return;
                };
                n = epic;
                Gate::Ready
            }
        } else {
            Gate::Ready
        };
        let offer = self.rt.installs.offers.remove(n);
        let Some(row) = self
            .rt
            .installs
            .updates
            .iter()
            .find(|r| r.matches(&offer.target))
            .cloned()
        else {
            return;
        };
        // Never overwrite an earlier manual pause, including one just restored on disk.
        match offer.prepare(&registry(), row, gate) {
            Ok(job) => self.rt.installs.jobs.push(job),
            Err(e) => {
                crate::native::log(e);
                return;
            }
        }
        self.publish_jobs(cx);
        self.run_queue(cx);
    }
}

pub(super) struct Scan {
    pub source: Launch,
    pub title: String,
    pub owner: Option<u64>,
    pub version: String,
    pub revision: Option<(String, Option<External>)>,
}

impl Launcher {
    // Discovery can show a manual update without choosing whose license to use.
    // Epic build labels are opaque, so conflicting catalogs cannot be ordered.
    fn epic_update_available(&self, target: &Target, installed: &str) -> Option<bool> {
        let mut versions = self
            .rt
            .owners(target)
            .into_iter()
            .filter_map(|owner| self.confirmed_version(target, owner));
        let first = versions.next()?;
        versions.all(|v| v == first).then_some(first != installed)
    }

    pub(super) fn apply_scans(
        &mut self,
        scans: &[Scan],
        public: &std::collections::HashMap<u32, u64>,
        cx: &mut Cx,
    ) {
        let mut rows = vec![];
        let mut known = vec![];
        let mut offers = vec![];
        let mut steam_updates = std::collections::HashMap::new();
        let mut unverified = std::collections::HashSet::new();
        let visible = self
            .games
            .iter()
            .filter(|g| self.public_game(g))
            .flat_map(|g| g.sources.iter())
            .map(|s| (&s.target, &s.dir))
            .collect::<std::collections::HashSet<_>>();
        let mut seen = std::collections::HashSet::new();
        for Scan {
            source: s,
            title,
            owner,
            version,
            revision,
        } in scans
        {
            if version.is_empty()
                || self.rt.installs.contains(&s.target)
                || !visible.contains(&(&s.target, &s.dir))
                || !seen.insert(&s.target)
            {
                continue;
            }
            // A damaged DASH installation must stay on the explicit repair
            // path. Suppress stale Update rows but retain real external I/O.
            if self.needs_repair(s) {
                known.push(s.target.clone());
                continue;
            }
            if revision.is_none() {
                unverified.insert(s.target.clone());
            }
            let selected = self.rt.update_owner(&s.target);
            let confirmed = selected
                .filter(|id| Some(*id) == *owner)
                .and_then(|id| self.confirmed_version(&s.target, id));
            let update = match &s.target {
                Target::Steam(id) => {
                    let owner_build = confirmed
                        .as_ref()
                        .and_then(|v| v.parse().ok())
                        .or_else(|| self.owner_steam_build(*id));
                    let latest = public.get(id).copied();
                    let update = steam::update_available(version, owner_build, latest);
                    if let (Some(true), Some(build)) = (update, owner_build.max(latest)) {
                        steam_updates.insert(*id, (s.dir.clone(), build));
                    }
                    update
                }
                Target::Epic(_) if selected.is_none() => {
                    self.epic_update_available(&s.target, version)
                }
                Target::Epic(_) => confirmed.as_ref().map(|v| v != version),
                _ => None,
            };
            let Some(changed) = update else { continue };
            known.push(s.target.clone());
            if !changed {
                continue;
            }
            let mut row = Transfer::pending(
                s.target.clone(),
                title.clone(),
                Some(library::drive(&s.dir)),
            );
            row.requested = None;
            row.phase = Phase::Update;
            rows.push(row);
            if let (Some((transaction, external)), Some(owner), Some(after)) =
                (revision, selected, confirmed)
            {
                if !newer(&s.target, version, &after)
                    || !consistent(&s.target, version, external.as_ref())
                {
                    continue;
                }
                if let Target::Steam(id) = s.target {
                    if public
                        .get(&id)
                        .is_some_and(|latest| latest.to_string() != after)
                    {
                        continue;
                    }
                }
                let Some(identity) = self.rt.identity(owner) else {
                    continue;
                };
                offers.push(Offer {
                    target: s.target.clone(),
                    directory: s.dir.clone(),
                    profile: self.rt.profile_key,
                    owner,
                    identity,
                    before: version.clone(),
                    after,
                    transaction: transaction.clone(),
                    external: external.clone(),
                    scanned: Instant::now(),
                });
            }
        }
        let queue = &mut self.rt.installs;
        // The last projection may still contain our previous offer. Remove
        // it even when the new scan has no authoritative version for it.
        self.rt
            .transfers
            .retain(|row| row.phase != Phase::Update || !queue.updates.contains(row));
        queue.unverified = unverified;
        queue.offers = offers;
        queue.steam_updates = steam_updates;
        queue.known = known;
        queue.updates = rows;
        self.publish_jobs(cx);
        self.wake_transfers();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;
    #[test]
    fn manual_install_never_downgrades_or_mistakes_a_repair_for_an_update() {
        for actual in ["", "broken", "0", "90", "100", "109"] {
            assert_eq!(
                check_steam_build(actual, Some(110), Some("100"), Some("95")),
                Err(CHANGED)
            );
        }
        assert!(check_steam_build("110", Some(110), Some("100"), None).is_ok());
        assert!(check_steam_build("115", Some(110), Some("100"), Some("112")).is_ok());
        assert!(check_steam_build("100", None, Some("100"), Some("100")).is_ok());
        assert_eq!(
            check_steam_build("99", None, Some("100"), None),
            Err(CHANGED)
        );
        assert_eq!(
            check_steam_build("101", None, None, Some("102")),
            Err(CHANGED)
        );
        assert!(check_steam_build("1", None, None, None).is_ok());
    }
    #[test]
    fn pending_agreements_allow_only_ready_epic_offers_to_pass() {
        let offer = |target| Offer {
            target,
            owner: 5,
            identity: "77".into(),
            profile: 77,
            directory: PathBuf::from(r"D:\Games\Demo"),
            before: "49".into(),
            after: "51".into(),
            transaction: "a".into(),
            external: None,
            scanned: Instant::now(),
        };
        let queue = Queue {
            offers: vec![
                offer(Target::Steam(42)),
                offer(Target::Steam(43)),
                offer(Target::Epic("ns:item:stale".into())),
                offer(Target::Epic("ns:item:ready".into())),
            ],
            ..Default::default()
        };
        let ready = |o: &Offer| !matches!(&o.target, Target::Epic(app) if app.ends_with("stale"));
        assert_eq!(queue.next_offer(false, ready), Some(0));
        assert_eq!(queue.next_offer(true, ready), Some(3));
        assert_eq!(queue.next_offer(true, |_| false), None);
        assert_eq!(queue.next_offer(false, ready), Some(0));
    }

    #[test]
    fn guards_use_exact_build_revision_and_location() {
        let mut o = Offer {
            target: Target::Steam(42),
            owner: 5,
            identity: "77".into(),
            profile: 77,
            directory: PathBuf::from(r"D:\Games\Demo"),
            before: "49".into(),
            after: "51".into(),
            transaction: "a".into(),
            external: None,
            scanned: Instant::now(),
        };
        let mut rec = Record {
            title: String::new(),
            target: o.target.clone(),
            directory: o.directory.clone(),
            version: o.before.clone(),
            bytes: 1,
            index: "index".into(),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: false,
            entry: Default::default(),
            retained_exe: None,
            transaction: o.transaction.clone(),
        };
        assert!(o.accepts(&rec, "51", None));
        assert!(!o.accepts(&rec, "52", None));
        assert!(!o.accepts(&rec, "51", Some(External::Version("52".into()))));
        o.external = Some(External::EpicVerified);
        assert!(!o.accepts(&rec, "51", o.external.clone()));
        o.external = None;
        o.after = "48".into();
        assert!(!o.accepts(&rec, "48", None));
        o.target = Target::Epic("abc".into());
        rec.target = o.target.clone();
        o.after = "build-5.0-rc".into();
        assert!(o.accepts(&rec, &o.after, None));
        o.external = Some(External::Version("unrelated release".into()));
        assert!(!o.accepts(&rec, &o.after, o.external.clone()));
        // The worker must see the same source state at publication. An equal
        // version label alone cannot replace a fingerprint the scan verified.
        for source in [External::EpicVerified, External::EpicRemoved] {
            o.external = Some(source);
            assert!(o.accepts(&rec, &o.after, o.external.clone()));
            assert!(!o.accepts(&rec, &o.after, Some(External::EpicConflict)));
            assert!(!o.accepts(&rec, &o.after, Some(External::Version(rec.version.clone()))));
            assert!(!o.accepts(&rec, &o.after, None));
        }
        assert!(!o.accepts(&rec, &o.after, Some(External::EpicVerified)));
        o.external = Some(External::EpicConflict);
        assert!(!o.accepts(&rec, &o.after, o.external.clone()));
        o.external = None;
        rec.transaction = "new".into();
        assert!(!o.accepts(&rec, &o.after, None));
        assert!(overlaps(&o.directory, Path::new(r"d:\games\demo\DATA")));
        assert!(!overlaps(&o.directory, Path::new(r"D:\Games\Demo2")));
        let prefs: library::Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs.game_updates, UpdatePolicy::Manual);
    }

    #[test]
    fn only_a_current_install_can_become_a_queued_background_job() {
        let sandbox = tempfile::tempdir().unwrap();
        let root = sandbox.path().join("registry");
        let dir = sandbox.path().join("game");
        fs::create_dir_all(&dir).unwrap();
        let o = Offer {
            target: Target::Steam(42),
            owner: 5,
            identity: "76561198000000007".into(),
            profile: 77,
            directory: dir.clone(),
            before: "49".into(),
            after: "51".into(),
            transaction: "a".into(),
            external: None,
            scanned: Instant::now(),
        };
        let mut row = Transfer::pending(o.target.clone(), "Test".into(), None);
        row.phase = Phase::Update;
        let rec = Record {
            title: String::new(),
            target: o.target.clone(),
            directory: dir.clone(),
            version: o.before.clone(),
            bytes: 1,
            index: "index".into(),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: false,
            entry: Default::default(),
            retained_exe: None,
            transaction: o.transaction.clone(),
        };
        assert!(o.clone().prepare(&root, row.clone(), Gate::Ready).is_err());
        let file = root.join("steam-42.json");
        transaction::write(&file, &rec.encoded().unwrap(), false).unwrap();
        let blocked = o.clone().prepare(&root, row.clone(), Gate::Review).unwrap();
        assert_eq!(blocked.row.phase, Phase::Paused);
        assert!(blocked.receipt.as_ref().unwrap().needs_review());
        // Isolate the normal path from the previous test receipt. A real user
        // can only continue this row after an explicit review.
        let ready_root = sandbox.path().join("approved");
        let root = ready_root;
        let file = root.join("steam-42.json");
        transaction::write(&file, &rec.encoded().unwrap(), false).unwrap();
        let job = o.clone().prepare(&root, row.clone(), Gate::Ready).unwrap();
        assert_eq!(job.owner, 5);
        assert!(job.background.is_some());
        assert!(job.row.native_update);
        assert_eq!(job.row.phase, Phase::Queued);
        assert!(job.receipt.as_ref().unwrap().check(&root, &dir).is_ok());
        assert_eq!(job.receipt.as_ref().unwrap().skip_build, Some(o.token()));
        assert!(o.clone().prepare(&root, row.clone(), Gate::Ready).is_err());
        let changed = Record {
            transaction: "b".into(),
            ..rec
        };
        transaction::write(&file, &changed.encoded().unwrap(), true).unwrap();
        assert!(job.receipt.as_ref().unwrap().check(&root, &dir).is_err());
        assert!(o.prepare(&root, row, Gate::Ready).is_err());
        assert!(fs::read_dir(dir).unwrap().next().is_none());
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn pause_inline_targets_the_running_copy_without_navigation(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = true;
            a.games = library::catalog();
            a.games.truncate(1);
            a.page = crate::P::Game(0);
            let mut row = Transfer::pending(Target::Steam(42), "Test".into(), Some('D'));
            row.phase = Phase::Downloading;
            row.total = 1_000;
            row.done = 444;
            a.rt.installs.preview_running(row.clone());
            assert_eq!(a.rt.installs.command(&row).0, "Пауза");
            a.rt.transfers.push(row);
            a.control_transfer(0, cx);
            assert!(a.page == crate::P::Game(0));
            let job = &a.rt.installs.jobs[0];
            assert!(job.stop.load(Ordering::Acquire) && !job.cancel && !job.resume);
            assert_eq!(job.row.done, 444);
        });
    }
    #[cfg(feature = "previews")]
    #[gpui::test]
    fn verification_pause_ignores_stale_actions_from_another_game_or_phase(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::studio::Cmd;
        for target in [Target::Steam(42), Target::Epic("test-epic".to_owned())] {
            let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            app.update(cx, |a, cx| {
                a.demo = true;
                a.page = crate::P::Game(0);
                a.scroll = 72.;
                let mut row = Transfer::pending(target, "Test".into(), Some('D'));
                row.phase = Phase::Verifying;
                a.rt.installs.preview_running(row.clone());
                a.rt.transfers = vec![row];
                let key = a.rt.transfer_key(0);
                assert_eq!(a.rt.transfer_command(&a.rt.transfers[0]).0, "Пауза");
                a.rt.transfers[0].phase = Phase::Staging;
                a.command(Cmd::Transfer(key), cx);
                a.command(Cmd::AskCancel(key), cx);
                assert!(a.rt.cancel_download.is_none());
                assert!(!a.rt.installs.jobs[0].stop.load(Ordering::Acquire));
                a.rt.transfers[0].phase = Phase::Verifying;
                a.rt.transfers
                    .insert(0, Transfer::pending(Target::Steam(1), "Other".into(), None));
                a.command(Cmd::Transfer(key), cx);
                assert!(!a.rt.installs.jobs[0].stop.load(Ordering::Acquire));
                let current = a.rt.transfer_key(1);
                a.command(Cmd::Transfer(current), cx);
                assert!(a.rt.installs.jobs[0].stop.load(Ordering::Acquire));
                a.command(Cmd::Transfer(current), cx);
                assert!(a.page == crate::P::Game(0) && a.scroll == 72.);
                assert!(a.rt.opened.is_empty());
            });
        }
    }

    #[gpui::test]
    fn secondary_update_does_not_replace_primary_or_redirect_pending_install(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = true;
            a.rt.loading = false;
            let _rx = a.rt.steam.test_update_catalog(42, 52);
            let mut other = crate::accounts::Steam::default();
            let _rx2 = other.test_update_catalog(42, 52);
            other.generation = 56;
            other.id = Some(76561198000000008);
            a.rt.accounts.steam.push(other);
            a.rt.accounts.invalidate_owners();
            a.games = library::catalog();
            a.games.truncate(1);
            let steam = Target::Steam(42);
            let primary = Launch {
                target: Target::Epic("epic-app".into()),
                dir: PathBuf::from(r"D:\Games\Epic"),
                bytes: 1,
            };
            let secondary = Launch {
                target: steam.clone(),
                dir: PathBuf::from(r"D:\Games\Steam"),
                bytes: 1,
            };
            let g = &mut a.games[0];
            g.sources = vec![primary.clone(), secondary.clone()];
            g.steam = 42;
            g.owned = true;
            let mut row = Transfer::pending(steam.clone(), g.title.clone(), None);
            row.phase = Phase::Update;
            a.rt.transfers = vec![row];
            a.control_transfer(0, cx);
            assert!(a.popup == D::Owners(0));
            assert_eq!(a.owner_source(0).unwrap().0, 1);
            assert!(a.games[0].sources[0].target == primary.target);
            a.games[0].sources.reverse();
            assert_eq!(a.owner_source(0).unwrap().0, 0);
            a.games[0].sources[0].dir = PathBuf::from(r"E:\Unrelated");
            assert!(a.owner_source(0).is_none());
            a.act(crate::A::Dismiss, cx);
            assert!(a.rt.accounts.pending_install.is_none());
        });
    }

    fn scan_fixture(a: &mut Launcher, target: Target) -> [Scan; 1] {
        a.demo = true;
        a.rt.loading = false;
        a.rt.profile_key = a.rt.selected_profile_key();
        a.rt.installs.tracker_ready = true;
        a.games = library::catalog();
        a.games.truncate(1);
        let g = &mut a.games[0];
        g.steam = match target {
            Target::Steam(id) => id,
            _ => 0,
        };
        g.owned = true;
        g.favorite = false;
        let owner = a.rt.update_owner(&target);
        let source = Launch {
            target,
            dir: PathBuf::from(r"D:\Games\Demo"),
            bytes: 1000,
        };
        g.sources = vec![source.clone()];
        [Scan {
            source,
            title: g.title.clone(),
            owner,
            version: "50".into(),
            revision: Some(("abc".into(), None)),
        }]
    }

    #[gpui::test]
    fn running_update_follows_owner_across_profiles_until_license_loss(
        cx: &mut gpui::TestAppContext,
    ) {
        let launcher = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |a, cx| {
            let _rx = a.rt.steam.test_update_catalog(42, 52);
            let scans = scan_fixture(a, Target::Steam(42));
            a.rt.installs.restored.insert(55);
            a.rt.prefs.game_updates = UpdatePolicy::All;
            a.apply_scans(&scans, &Default::default(), cx);
            let offer = a.rt.installs.offers.remove(0);
            assert!(offer.ready(a));
            let mut row = a.rt.installs.updates[0].clone();
            row.phase = Phase::Downloading;
            let stop = Arc::new(AtomicBool::new(false));
            a.rt.installs.jobs.push(Job {
                owner: offer.owner,
                receipt: None,
                row,
                dir: offer.directory.clone(),
                stop: stop.clone(),
                cancel: false,
                operation: Operation::Install,
                resume: false,
                run_now: false,
                play_during_session: false,
                move_files: Default::default(),
                background: Some(offer.clone()),
            });
            a.rt.installs.running = true;

            let mut other = crate::accounts::Steam::default();
            let _rx2 = other.test_update_catalog(42, 53);
            other.generation = 56;
            other.id = Some(76561198000000008);
            let original = std::mem::replace(&mut a.rt.steam, other);
            a.rt.accounts.steam.push(original);
            a.rt.accounts.invalidate_owners();
            a.rt.profile_key = a.rt.selected_profile_key();
            a.rt.prefs.game_updates = UpdatePolicy::Manual;
            assert_ne!(a.rt.profile_key, offer.profile);
            assert!(!offer.ready(a));
            a.recheck_running_update();
            assert!(!stop.load(Ordering::Acquire));

            a.rt.steam_game = 42;
            assert!(!offer.safe_to_update(a));
            a.rt.steam_game = 0;
            a.rt.installs.external.push(offer.target.clone());
            assert!(!offer.safe_to_update(a));
            a.rt.installs.external.clear();
            assert!(offer.safe_to_update(a));

            a.rt.accounts.steam[0].games = Some(Arc::new(vec![]));
            a.rt.accounts.invalidate_owners();
            assert_eq!(a.rt.owners(&offer.target), vec![56]);
            a.recheck_running_update();
            assert!(stop.load(Ordering::Acquire));
            assert!(!a.rt.installs.jobs[0].resume);
        });
    }

    fn epic_account(slot: u64, version: &str) -> crate::accounts::epic::Epic {
        use crate::accounts::epic::{Epic, GameLicense, Library};
        use egs_api::{api::types::account::UserData, EpicGames};
        let mut e = Epic::default();
        e.generation = slot;
        e.id = format!("{slot:032x}");
        let mut user = UserData::new();
        user.account_id = Some(e.id.clone());
        let mut api = EpicGames::new();
        api.set_user_details(user);
        e.session = Some(Arc::new(api));
        e.latest_catalog = Some(Instant::now());
        e.library = Some(Arc::new(Library {
            id: e.id.clone(),
            games: vec![GameLicense {
                app: "studio:base:artifact".into(),
                version: version.into(),
                ..Default::default()
            }],
            ..Default::default()
        }));
        e
    }

    #[gpui::test]
    fn epic_source_state_only_relaxes_the_stale_version_check(cx: &mut gpui::TestAppContext) {
        let launcher = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |a, cx| {
            a.rt.egs = epic_account(1, "52");
            a.rt.accounts.invalidate_owners();
            let target = Target::Epic("studio:base:artifact".into());
            let mut scans = scan_fixture(a, target.clone());
            assert_eq!(scans[0].owner, Some(1));
            a.rt.prefs.game_updates = UpdatePolicy::All;
            for (source, automatic) in [
                (External::Version("49".into()), false),
                (External::Version("50".into()), true),
                (External::EpicConflict, false),
                (External::EpicRemoved, true),
                (External::EpicVerified, true),
            ] {
                scans[0].revision = Some(("abc".into(), Some(source)));
                a.apply_scans(&scans, &Default::default(), cx);
                assert_eq!(a.rt.installs.updates.len(), 1);
                assert_eq!(a.rt.installs.offers.len(), usize::from(automatic));
            }
            let offer = a.rt.installs.offers[0].clone();
            assert!(offer.safe_to_update(a));
            a.rt.installs.external.push(target);
            assert!(!offer.safe_to_update(a));
            // The overlay can hide the actual external row behind our job.
            a.rt.installs.external[0] = Target::Epic("artifact".into());
            assert!(!offer.safe_to_update(a));
            a.rt.installs.external[0] = Target::Epic("other:base:artifact".into());
            assert!(offer.safe_to_update(a));
            a.rt.installs.external.clear();
            a.rt.accounts.epic.push(epic_account(2, "52"));
            a.rt.accounts.invalidate_owners();
            a.apply_scans(&scans, &Default::default(), cx);
            assert!(a.rt.installs.offers.is_empty());
        });
    }

    #[gpui::test]
    fn epic_discovery_requires_agreement_but_does_not_choose_an_owner(
        cx: &mut gpui::TestAppContext,
    ) {
        let launcher = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |a, cx| {
            a.rt.egs = epic_account(1, "52");
            a.rt.accounts.epic.push(epic_account(2, "52"));
            let scans = scan_fixture(a, Target::Epic("studio:base:artifact".into()));
            assert_eq!(scans[0].owner, None);
            a.rt.prefs.game_updates = UpdatePolicy::All;
            a.apply_scans(&scans, &Default::default(), cx);
            assert_eq!(a.rt.installs.updates.len(), 1);
            assert!(a.rt.installs.offers.is_empty());
            a.queue_source(0, 0, None, cx);
            assert!(a.popup == D::Owners(0));
            assert!(a.rt.installs.jobs.is_empty());

            a.rt.accounts.epic[0] = epic_account(2, "53");
            a.apply_scans(&scans, &Default::default(), cx);
            assert!(a.rt.installs.updates.is_empty());
            assert!(a.rt.installs.known.is_empty());
            assert!(!a
                .rt
                .transfers
                .iter()
                .any(|t| t.matches(&scans[0].source.target)));
            a.rt.accounts.epic[0].library = None;
            a.rt.accounts.invalidate_owners();
            a.apply_scans(&scans, &Default::default(), cx);
            assert_eq!(a.rt.installs.updates.len(), 1);
            assert!(a.rt.installs.offers.is_empty());
            a.rt.egs.latest_catalog = None;
            a.apply_scans(&scans, &Default::default(), cx);
            assert!(a.rt.installs.updates.is_empty());
        });
    }

    #[gpui::test]
    fn repair_keeps_priority_over_patch_notices_and_automatic_jobs(cx: &mut gpui::TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let _rx = a.rt.steam.test_update_catalog(42, 52);
            let scans = scan_fixture(a, Target::Steam(42));
            a.rt.installs.restored.insert(55);
            a.rt.prefs.game_updates = UpdatePolicy::All;
            a.apply_scans(&scans, &Default::default(), cx);
            let old = a.rt.installs.offers[0].clone();
            assert!(old.ready(a));
            let src = &scans[0].source;
            a.rt.repair.insert((src.target.clone(), src.dir.clone()));
            assert!(!old.safe_to_update(a));
            a.apply_scans(&scans, &Default::default(), cx);
            assert!(a.rt.installs.offers.is_empty());
            assert!(a.rt.installs.updates.is_empty());
            assert!(!a.rt.transfers.iter().any(|t| t.matches(&src.target)));
            a.rt.repair.clear();
            a.apply_scans(&scans, &Default::default(), cx);
            assert_eq!(a.rt.installs.updates.len(), 1);
        });
    }

    #[gpui::test]
    fn scan_respects_opt_in_hidden_games_active_owner_and_cancellation(
        cx: &mut gpui::TestAppContext,
    ) {
        let launcher = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        launcher.update(cx, |a, cx| {
            let _rx = a.rt.steam.test_update_catalog(42, 52);
            let target = Target::Steam(42);
            let scans = scan_fixture(a, target.clone());
            let s = scans[0].source.clone();
            let uid = a.games[0].uid.clone();
            a.rt.installs.restored.insert(55);
            a.apply_scans(&scans, &Default::default(), cx);
            assert_eq!(a.rt.installs.updates.len(), 1);
            let o = a.rt.installs.offers[0].clone();
            assert!(!o.ready(a));
            a.popup = D::UpdatePolicy;
            a.rt.prefs.disable_update_scan = true;
            a.act(
                crate::A::Ui(crate::studio::Cmd::UpdatePolicy(UpdatePolicy::Favorites)),
                cx,
            );
            assert!(!a.rt.prefs.disable_update_scan);
            assert!(a.popup == D::None);
            assert!(!o.ready(a));
            a.games[0].favorite = true;
            assert!(o.ready(a));
            a.rt.installs.checking = true;
            assert!(!o.ready(a));
            a.apply_scans(&scans, &[(42, 53)].into_iter().collect(), cx);
            assert_eq!(
                a.requested_version(&target, &s.dir, 55).as_deref(),
                Some("53")
            );
            assert_ne!(
                a.requested_version(&target, &s.dir.join("other"), 55)
                    .as_deref(),
                Some("53")
            );
            assert!(a.rt.installs.offers.is_empty());
            a.rt.installs.checking = false;
            a.apply_scans(&scans, &Default::default(), cx);
            a.rt.installs.restoring = true;
            assert!(!o.ready(a));
            a.rt.installs.restoring = false;
            a.rt.steam_game = 42;
            assert!(!o.ready(a));
            a.rt.steam_game = 0;
            a.rt.installs.external.push(target.clone());
            assert!(!o.ready(a));
            a.rt.installs.external.clear();
            a.rt.prefs.private.insert(uid.clone());
            assert!(!o.ready(a));
            a.rt.prefs.private.clear();
            a.rt.prefs.hidden.insert(uid.clone());
            assert!(!o.ready(a));
            a.rt.prefs.hidden.clear();
            a.popup = D::Sources(0);
            let (ticket, _) = a.update_setting(0).unwrap();
            let toggle = crate::A::Ui(crate::studio::Cmd::AutoGame(0, ticket));
            a.act(toggle, cx);
            assert!(!o.ready(a));
            a.act(toggle, cx);
            assert!(o.ready(a));
            a.rt.installs.jobs.push(Job {
                owner: 55,
                receipt: None,
                row: a.rt.installs.updates[0].clone(),
                dir: s.dir,
                stop: Arc::default(),
                cancel: false,
                operation: Operation::Install,
                resume: false,
                run_now: false,
                play_during_session: false,
                move_files: Default::default(),
                background: None,
            });
            a.manage_install(&target, true, cx);
            assert!(!o.ready(a));
            let saved = serde_json::to_string(&a.rt.prefs).unwrap();
            a.rt.prefs = serde_json::from_str(&saved).unwrap();
            assert!(!o.ready(a));
            let _rx2 = a.rt.steam.test_update_catalog(42, 53);
            a.apply_scans(&scans, &Default::default(), cx);
            assert!(a.rt.installs.offers[0].ready(a));
            a.rt.profile_key += 1;
            assert!(!a.rt.installs.offers[0].ready(a));
            a.rt.prefs.hidden.insert(uid);
            a.apply_scans(&scans, &Default::default(), cx);
            assert!(a.rt.installs.offers.is_empty());
            assert!(a.rt.installs.updates.is_empty());
        });
    }
}
