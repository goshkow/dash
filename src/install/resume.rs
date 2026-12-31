//! Queue receipts carry neither credentials nor executable commands. Paths
//! always come from the current library or the current DASH drive list.
use super::*;
use crate::agreements::Gate;
use crate::model::Store;
use sha2::{Digest, Sha256};

pub(super) const SAVE_ERROR: &str =
    "Не удалось сохранить очередь загрузок. Проверьте доступ к диску";
// Component choices use a small mask and a build hash. Keep the existing
// receipt limit and never write an entry too large to restore.
const RECEIPT_LIMIT: usize = 8192;

pub(super) fn fingerprint(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn owner_key(store: Store, identity: &str) -> Option<String> {
    let platform = match store {
        Store::Steam if identity.parse::<u64>().is_ok_and(|v| v != 0) => "steam",
        Store::Epic if identity.len() == 32 && identity.bytes().all(|c| c.is_ascii_hexdigit()) => {
            "epic"
        }
        _ => return None,
    };
    Some(fingerprint(&format!(
        "{platform}:{}",
        identity.to_ascii_lowercase()
    )))
}

fn folder(root: &Path, owner: &str) -> Result<PathBuf> {
    if owner.len() != 64 || !owner.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(PATH_ERROR);
    }
    let dir = root.join("downloads-v1").join(owner);
    storage::check_root(&dir)?;
    Ok(dir)
}

fn baseline(root: &Path, target: &Target) -> Result<String> {
    transaction::ready_at(root, target)?;
    Ok(transaction::record(root, target)?.map_or_else(String::new, |r| r.transaction))
}

fn now_order() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(u64::MAX as u128) as u64
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    owner: String,
    target: Target,
    drive: char,
    location: String,
    pub(super) fresh: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) verify_files: bool,
    // Legacy Steam jobs predate the in-launcher agreements screen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) terms_checked: bool,
    paused: bool,
    #[serde(default)]
    progress: (u64, u64),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    payload: Option<(u64, u64)>,
    before: String,
    order: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) skip_build: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) steam_floor: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) choice: Option<Choice>,
    #[serde(skip)]
    pub automatic: bool,
}

impl Receipt {
    #[cfg(test)]
    pub fn create(
        root: &Path,
        identity: &str,
        target: &Target,
        dir: &Path,
        fresh: bool,
    ) -> Result<Self> {
        Self::start(root, identity, target, dir, fresh, None, None, None, false)
    }

    #[cfg(test)]
    pub(super) fn manual(
        root: &Path,
        identity: &str,
        target: &Target,
        dir: &Path,
        fresh: bool,
        version: Option<&str>,
        choice: Option<Choice>,
    ) -> Result<Self> {
        Self::start(root, identity, target, dir, fresh, None, version, choice, false)
    }

    pub(super) fn new_update(
        root: &Path,
        identity: &str,
        target: &Target,
        dir: &Path,
        version: &str,
        gate: Gate,
    ) -> Result<Self> {
        Self::start(
            root,
            identity,
            target,
            dir,
            false,
            Some(gate),
            Some(version),
            None,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn start(
        root: &Path,
        identity: &str,
        target: &Target,
        dir: &Path,
        fresh: bool,
        background: Option<Gate>,
        version: Option<&str>,
        choice: Option<Choice>,
        verify_files: bool,
    ) -> Result<Self> {
        let owner = owner_key(target.store(), identity).ok_or(PATH_ERROR)?;
        storage::check_root(dir)?;
        let before = baseline(root, target)?;
        let skip_build = version
            .filter(|_| !fresh)
            .map(|v| automatic::suppression(identity, dir, &before, v));
        let receipt = Self {
            owner,
            target: target.clone(),
            drive: library::drive(dir),
            location: fingerprint(dir.to_str().ok_or(PATH_ERROR)?),
            fresh,
            verify_files,
            terms_checked: matches!(target, Target::Steam(_)) && background != Some(Gate::Review),
            paused: background == Some(Gate::Review),
            progress: (0, 0),
            payload: None,
            before,
            skip_build,
            choice,
            steam_floor: version
                .filter(|_| matches!(target, Target::Steam(_)))
                .and_then(|v| v.parse().ok())
                .filter(|v| *v > 0),
            order: now_order(),
            automatic: false,
        };
        if !receipt.valid_choice(dir) {
            return Err(PATH_ERROR);
        }
        receipt.write(root, background.is_none())?;
        Ok(receipt)
    }

    pub(super) fn needs_review(&self) -> bool {
        matches!(self.target, Target::Steam(_)) && !self.terms_checked
    }

    pub(super) fn revision(&self) -> u64 {
        self.order
    }

    pub(super) fn matches_source(&self, source: &Launch, directory: &Path) -> bool {
        self.target == source.target
            && if self.fresh {
                source.dir.as_os_str().is_empty()
            } else {
                source.dir == directory
            }
    }

    fn path(&self, root: &Path) -> Result<PathBuf> {
        if key(&self.target).is_empty() {
            return Err(PATH_ERROR);
        }
        checked(
            &folder(root, &self.owner)?,
            Path::new(&format!("{}.queue", key(&self.target))),
        )
    }

    fn save(&self, root: &Path) -> Result<()> {
        self.write(root, true)
    }
    fn write(&self, root: &Path, replace: bool) -> Result<()> {
        let payload = serde_json::to_vec(self).map_err(|_| PATH_ERROR)?;
        if payload.len() > RECEIPT_LIMIT {
            return Err(SAVE_ERROR);
        }
        transaction::write(&self.path(root)?, &payload, replace)
    }

    fn set_pause(
        &mut self,
        root: &Path,
        paused: bool,
        priority: Option<u64>,
        progress: (u64, u64),
    ) -> Result<()> {
        let progress = if paused { progress } else { (0, 0) };
        // The worker may acknowledge the same pause after an earlier failed
        // write. Equal in-memory counters do not imply a durable receipt.
        self.paused = paused;
        self.progress = progress;
        if !paused {
            self.payload = None;
        }
        if let Some(order) = priority {
            self.order = order;
            self.automatic = false;
        }
        self.save(root)
    }

    fn remove(&self, root: &Path) -> Result<()> {
        let path = self.path(root)?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(SAVE_ERROR),
        }
    }

    fn for_owner(root: &Path, owner: &str) -> Vec<Self> {
        let Ok(dir) = folder(root, owner) else {
            return vec![];
        };
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if !path.extension().is_some_and(|s| s == "queue")
                    || entry.metadata().ok()?.len() > RECEIPT_LIMIT as u64
                {
                    return None;
                }
                let state: Self = transaction::read(&path).ok()?;
                (state.owner == owner && state.path(root).ok()? == path).then_some(state)
            })
            .collect()
    }

    pub fn belongs_to(&self, identity: &str) -> bool {
        owner_key(self.target.store(), identity).as_ref() == Some(&self.owner)
    }

    fn valid_choice(&self, dir: &Path) -> bool {
        self.choice.as_ref().is_none_or(|selection| {
            self.fresh != selection.is_change()
                && selection.matches_before(&self.before)
                && matches!(&self.target, Target::Epic(app) if selection.suitable(app, dir))
        })
    }

    pub fn check(&self, root: &Path, dir: &Path) -> Result<()> {
        storage::check_root(dir)?;
        if self.drive != library::drive(dir)
            || self.location != fingerprint(dir.to_str().ok_or(PATH_ERROR)?)
            || !self.valid_choice(dir)
            || baseline(root, &self.target)? != self.before
        {
            return Err("Место установки или версия игры изменились. Создайте загрузку заново");
        }
        if self.automatic && !empty_except_stage(dir, &self.target)? {
            return Err("В папке игры появились файлы. Проверьте её перед продолжением");
        }
        Ok(())
    }

    fn restore(
        mut self,
        root: &Path,
        owner: u64,
        identity: &str,
        source: &Launch,
        title: &str,
        managed_root: Option<&Path>,
    ) -> Result<Job> {
        if !self.belongs_to(identity)
            || self.target != source.target
            || self.fresh != source.dir.as_os_str().is_empty()
        {
            return Err(PATH_ERROR);
        }
        let dir = if self.fresh {
            managed_root.ok_or(DISK_ERROR)?.join(key(&source.target))
        } else {
            storage::check_root(&source.dir)?;
            if !source.dir.is_dir() {
                return Err(PATH_ERROR);
            }
            source.dir.clone()
        };
        self.check(root, &dir)?;
        // A late background read must not undo an intervening cancel or pause.
        if transaction::read::<Self>(&self.path(root)?)? != self {
            return Err(PATH_ERROR);
        }
        self.automatic = self.fresh
            && !self.paused
            && !self.needs_review()
            && empty_except_stage(&dir, &self.target)?;
        let mut row = Transfer::pending(source.target.clone(), title.to_owned(), Some(self.drive));
        row.requested = None;
        row.native_update = !self.fresh;
        // A paused row may show the last meter reading. Nothing uses those
        // numbers to skip verification once the job is started again.
        if self.paused {
            row.total = self.progress.1;
            row.done = self.progress.0.min(row.total);
            row.payload = self.payload.filter(|&(done, total)| done <= total);
        }
        if let Some(choice) = &self.choice {
            row.total = choice.bytes();
            row.done = row.done.min(row.total);
        }
        row.phase = if self.automatic {
            Phase::Queued
        } else {
            Phase::Paused
        };
        Ok(Job {
            owner,
            row,
            dir,
            stop: Arc::default(),
            cancel: false,
            operation: Operation::Install,
            resume: false,
            run_now: false,
            play_during_session: false,
            move_files: Default::default(),
            background: None,
            receipt: Some(self),
        })
    }
}

fn empty_except_stage(dir: &Path, target: &Target) -> Result<bool> {
    let partial = transaction::stage(dir, target)?;
    if !dir.try_exists().map_err(|_| DISK_ERROR)? {
        return Ok(true);
    }
    for entry in fs::read_dir(dir).map_err(|_| DISK_ERROR)? {
        let entry = entry.map_err(|_| DISK_ERROR)?;
        if entry.path() != partial || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            return Ok(false);
        }
    }
    Ok(true)
}

impl Job {
    // A scheduled restart must check the current terms even when a previous
    // session accepted an earlier revision. Reordering it uses the same gate.
    pub(super) fn review_receipt(&self) -> Option<&Receipt> {
        let receipt = self.receipt.as_ref()?;
        (matches!(self.row.target, Target::Steam(_))
            && (self.row.phase == Phase::Paused
                || (self.row.phase == Phase::Queued && receipt.automatic)))
            .then_some(receipt)
    }

    pub(super) fn wait_for_review(&mut self, root: &Path) {
        self.row.phase = Phase::Paused;
        if let Some(receipt) = &mut self.receipt {
            receipt.terms_checked = false;
            receipt.automatic = false;
            receipt.payload = self.row.payload;
            // Even if persistence fails, retain the in-memory gate. The stale
            // on-disk automatic job must go through this check on restart.
            if receipt
                .set_pause(root, true, None, (self.row.done, self.row.total))
                .is_err()
            {
                crate::native::log(SAVE_ERROR);
            }
        }
    }

    pub(super) fn forget_receipt(&mut self) {
        if self
            .receipt
            .take()
            .is_some_and(|r| r.remove(&registry()).is_err())
        {
            crate::native::log(SAVE_ERROR);
        }
    }

    pub(super) fn remember_pause(&mut self, paused: bool, priority: Option<u64>) -> bool {
        let saved = self.remember_pause_at(&registry(), paused, priority);
        if !saved {
            crate::native::log(SAVE_ERROR);
        }
        saved
    }

    fn remember_pause_at(&mut self, root: &Path, paused: bool, priority: Option<u64>) -> bool {
        let Some(receipt) = &mut self.receipt else {
            return true;
        };
        // A patch may resume in this session when the game ends. On restart
        // it always waits for review, so keep its last counters on disk.
        let paused = paused || !receipt.fresh;
        receipt.payload = self.row.payload;
        if receipt
            .set_pause(root, paused, priority, (self.row.done, self.row.total))
            .is_err()
        {
            // Only a fresh install could resume automatically from a stale
            // record. A patch can safely keep its last successful checkpoint.
            if paused && receipt.fresh {
                let _ = receipt.remove(root);
            }
            return false;
        }
        true
    }
}

impl Queue {
    pub(super) fn priority(&self) -> u64 {
        self.jobs
            .iter()
            .filter_map(|j| j.receipt.as_ref().map(|r| r.order))
            .min()
            .unwrap_or_else(now_order)
            .saturating_sub(1)
    }
}

impl Launcher {
    // A transient license refresh is not a negative lookup. Do not mark the
    // slot as restored until provider() can evaluate its actual entitlements.
    fn receipt_session_ready(&self, store: Store, slot: u64) -> bool {
        match store {
            Store::Steam => self
                .rt
                .all_steam()
                .any(|s| s.generation == slot && !s.licenses_changing),
            Store::Epic => self.rt.all_epic().any(|e| {
                e.generation == slot
                    && e.session.as_ref().is_some_and(|session| {
                        let user = session.user_details();
                        user.account_id.as_deref() == Some(e.id.as_str())
                            && matches!(e.renewal_pending(user.expires_at), Ok(false))
                    })
            }),
            _ => false,
        }
    }

    pub(super) fn restore_downloads(&mut self, cx: &mut Cx) {
        if cfg!(any(test, feature = "previews"))
            || self.demo
            || self.rt.loading
            || !self.rt.installs.tracker_ready
        {
            return;
        }
        if self.rt.installs.restoring {
            return;
        }
        let loaded = &self.rt.installs.restored;
        let steam = self
            .rt
            .all_steam()
            .filter(|s| {
                !loaded.contains(&s.generation)
                    && s.connected()
                    && s.session.is_some()
                    && s.games.is_some()
                    && self.receipt_session_ready(Store::Steam, s.generation)
            })
            .filter_map(|s| Some((s.generation, owner_key(Store::Steam, &s.id?.to_string())?)));
        let epic = self
            .rt
            .all_epic()
            .filter(|e| {
                !loaded.contains(&e.generation)
                    && e.session.is_some()
                    && e.library.as_ref().is_some_and(|lib| lib.id == e.id)
                    && self.receipt_session_ready(Store::Epic, e.generation)
            })
            .filter_map(|e| Some((e.generation, owner_key(Store::Epic, &e.id)?)));
        let accounts: Vec<_> = steam.chain(epic).collect();
        if accounts.is_empty() {
            return;
        }
        self.rt.installs.restoring = true;
        let generation = self.rt.installs.version;
        let folders = self.rt.prefs.install_folders.clone();
        self.rt
            .installs
            .restored
            .extend(accounts.iter().map(|(slot, _)| *slot));
        let task = cx.background_executor().spawn(async move {
            let mut rows = vec![];
            for (slot, owner) in accounts {
                rows.extend(
                    Receipt::for_owner(&registry(), &owner)
                        .into_iter()
                        .map(|r| (slot, r)),
                );
            }
            rows.sort_by_key(|(_, r)| r.order);
            let roots = if rows.iter().any(|(_, r)| r.fresh) {
                destinations(&folders)
            } else {
                Default::default()
            };
            (rows, roots)
        });
        cx.spawn(async move |weak, cx| {
            let (rows, roots) = task.await;
            let _ = weak.update(cx, |app, cx| {
                app.rt.installs.restoring = false;
                if rows.is_empty() {
                    return;
                }
                if app.rt.installs.version != generation || app.rt.loading {
                    app.rt.installs.restored.clear();
                    return;
                }
                let mut changed = false;
                for (slot, receipt) in rows {
                    let target = &receipt.target;
                    let Some(identity) = app.rt.identity(slot) else {
                        continue;
                    };
                    if !receipt.belongs_to(&identity) {
                        continue;
                    }
                    // The session could start renewing during the disk read.
                    if !app.receipt_session_ready(target.store(), slot) {
                        app.rt.installs.restored.remove(&slot);
                        continue;
                    }
                    if app.rt.installs.contains(target)
                        || app.provider(target, slot).is_err()
                        || app
                            .rt
                            .transfers
                            .iter()
                            .any(|t| t.matches(target) && t.phase != Phase::Update)
                    {
                        continue;
                    }
                    let Some((g, source)) =
                        app.games.iter().filter(|g| !app.hidden(g)).find_map(|g| {
                            g.sources
                                .iter()
                                .find(|s| &s.target == target)
                                .map(|s| (g, s))
                        })
                    else {
                        continue;
                    };
                    let root = roots.get(&receipt.drive).map(|(dir, _)| dir.as_path());
                    if let Ok(job) =
                        receipt.restore(&registry(), slot, &identity, source, &g.title, root)
                    {
                        app.rt.installs.jobs.push(job);
                        changed = true;
                    }
                }
                if changed {
                    let queue = &mut app.rt.installs;
                    let first = usize::from(queue.running);
                    if queue.jobs[first..].iter().all(|j| j.receipt.is_some()) {
                        queue.jobs[first..].sort_by_key(|j| j.receipt.as_ref().map(|r| r.order));
                    }
                    app.publish_jobs(cx);
                    app.run_queue(cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "76561198000000007";
    const OTHER: &str = "76561198000000008";
    const EPIC: &str = "0123456789abcdef0123456789abcdef";

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, Launch) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("registry");
        let games = temp.path().join("DASH Games");
        let source = Launch {
            target: Target::Steam(7),
            dir: PathBuf::new(),
            bytes: 0,
        };
        (temp, root, games, source)
    }

    fn load(root: &Path) -> Receipt {
        load_for(root, Store::Steam, OWNER)
    }

    fn load_for(root: &Path, store: Store, identity: &str) -> Receipt {
        let mut rows = Receipt::for_owner(root, &owner_key(store, identity).unwrap());
        assert_eq!(rows.len(), 1);
        rows.pop().unwrap()
    }

    const GIB: u64 = 1 << 30;

    #[test]
    fn exit_checkpoint_preserves_user_pause_and_patch_bytes_across_restart() {
        for (target, identity) in [
            (Target::Steam(7), OWNER),
            (Target::Epic("ns:item:game".into()), EPIC),
        ] {
            for (fresh, paused, playing) in [
                (true, false, false),
                (true, true, false),
                (true, false, true),
                (false, false, false),
                (false, true, true),
                (false, false, true),
            ] {
                let (_temp, root, games, mut source) = fixture();
                source.target = target.clone();
                let dir = games.join(key(&target));
                fs::create_dir_all(&dir).unwrap();
                if !fresh {
                    source.dir = dir.clone();
                }
                Receipt::create(&root, identity, &target, &dir, fresh).unwrap();
                let restore = || {
                    load_for(&root, target.store(), identity)
                        .restore(&root, 87, identity, &source, "Game", Some(&games))
                        .unwrap()
                };
                let mut active = restore();
                active.row.phase = Phase::Downloading;
                active.row.done = 2 * GIB;
                active.row.total = 3 * GIB;
                active.row.payload = Some((GIB / 3, GIB));
                active.stop.store(paused, Ordering::Release);
                let mut queue = Queue {
                    jobs: vec![active],
                    running: true,
                    ..Default::default()
                };
                queue.set_hold(schedule::Hold {
                    playing: playing.then_some(1),
                    outside: false,
                });
                queue.stop_for_exit();
                queue.stop_for_exit();
                let job = &mut queue.jobs[0];
                assert!(job.stop.load(Ordering::Acquire) && !job.cancel);
                assert!(job.remember_pause_at(&root, !job.resume, None));
                assert_eq!(job.resume, (fresh || playing) && !paused);
                let next = restore();
                if fresh && !paused {
                    assert_eq!(next.row.phase, Phase::Queued);
                } else {
                    assert_eq!(next.row.phase, Phase::Paused);
                    assert_eq!((next.row.done, next.row.total), (2 * GIB, 3 * GIB));
                    assert_eq!(next.row.payload, Some((GIB / 3, GIB)));
                }
            }
        }
    }

    #[test]
    fn failed_exit_checkpoint_keeps_the_last_patch_receipt_only() {
        for fresh in [false, true] {
            let (_temp, root, games, mut source) = fixture();
            let dir = games.join(key(&source.target));
            fs::create_dir_all(&dir).unwrap();
            if !fresh {
                source.dir = dir.clone();
            }
            let receipt = Receipt::create(&root, OWNER, &source.target, &dir, fresh).unwrap();
            let path = receipt.path(&root).unwrap();
            let mut job = receipt
                .restore(&root, 87, OWNER, &source, "Game", Some(&games))
                .unwrap();
            if !fresh {
                job.row.payload = Some((GIB / 4, GIB));
                assert!(job.remember_pause_at(&root, true, None));
            }
            // Force a write failure without preventing deletion of the old file.
            job.receipt.as_mut().unwrap().skip_build = Some("x".repeat(RECEIPT_LIMIT));
            job.row.payload = Some((GIB / 2, GIB));
            assert!(!job.remember_pause_at(&root, true, None));
            if fresh {
                assert!(!path.try_exists().unwrap());
            } else {
                let next = load(&root)
                    .restore(&root, 87, OWNER, &source, "Game", Some(&games))
                    .unwrap();
                assert_eq!(next.row.phase, Phase::Paused);
                assert_eq!(next.row.payload, Some((GIB / 4, GIB)));
            }
        }
    }

    #[test]
    fn one_gib_steam_patch_on_a_hundred_gib_game_survives_pause_without_file_totals() {
        check_patch_resume(Target::Steam(7), OWNER);
    }

    #[test]
    fn one_gib_epic_patch_on_a_hundred_gib_game_survives_pause_without_file_totals() {
        check_patch_resume(Target::Epic("ns:item:game".into()), EPIC);
    }

    fn check_patch_resume(target: Target, identity: &str) {
        let (_temp, root, games, mut source) = fixture();
        source.dir = games.join(key(&target));
        source.target = target;
        fs::create_dir_all(&source.dir).unwrap();
        let mut saved = Receipt::new_update(
            &root,
            identity,
            &source.target,
            &source.dir,
            "105",
            Gate::Ready,
        )
        .unwrap();
        // Old receipts can only describe the full file set, not the patch.
        saved
            .set_pause(&root, true, None, (99 * GIB, 100 * GIB))
            .unwrap();
        let restore = || {
            load_for(&root, source.target.store(), identity)
                .restore(&root, 87, identity, &source, "Game", None)
                .unwrap()
        };
        let mut job = restore();
        assert!(job.row.native_update);
        assert_eq!(job.row.display_counts(), (0, 0));
        let meter = crate::install::tests::progress();
        let start = Instant::now();
        let mut sample = Sample::start(start);
        meter.total.store(100 * GIB, Ordering::Relaxed);
        meter.verified(98 * GIB);
        sample.update(&mut job.row, &meter, start + Duration::from_secs(1));
        assert_eq!(job.row.phase, Phase::Verifying);
        assert_eq!(
            (job.row.progress(), sample.estimate(&job.row)),
            (None, None)
        );
        assert_eq!(job.row.display_counts(), (0, 0));
        meter.set_download_bytes(GIB);
        meter.begin_depot();
        meter.received(GIB / 2);
        meter.downloaded(GIB / 4);
        meter.advance(GIB / 2);
        sample.update(&mut job.row, &meter, start + Duration::from_secs(2));
        assert_eq!(job.row.display_counts(), (GIB / 4, GIB));
        assert_eq!(
            (job.row.progress(), sample.estimate(&job.row)),
            (Some(0.25), Some(3))
        );
        assert!(job.remember_pause_at(&root, true, None));
        let mut resumed = restore();
        assert_eq!(resumed.row.phase, Phase::Paused);
        assert_eq!(resumed.row.display_counts(), (GIB / 4, GIB));
        assert!(resumed.row.eta().is_none());
        // Restart always rescans the installed files and partial blocks.
        let next = crate::install::tests::progress();
        next.total.store(100 * GIB, Ordering::Relaxed);
        next.verified(98 * GIB + GIB / 2);
        let mut sample = Sample::start(start);
        sample.update(&mut resumed.row, &next, start + Duration::from_secs(1));
        assert_eq!(resumed.row.display_counts(), (0, 0));
        next.set_download_bytes(3 * GIB / 4);
        next.begin_depot();
        sample.update(&mut resumed.row, &next, start + Duration::from_secs(2));
        assert_eq!(resumed.row.display_counts(), (0, 3 * GIB / 4));
        next.downloaded(3 * GIB / 4);
        next.advance(3 * GIB / 2);
        sample.update(&mut resumed.row, &next, start + Duration::from_secs(3));
        assert_eq!(resumed.row.phase, Phase::Verifying);
        assert_eq!(resumed.row.display_counts(), (0, 0));
        next.staging.store(true, Ordering::Release);
        sample.update(&mut resumed.row, &next, start + Duration::from_secs(4));
        assert_eq!(resumed.row.phase, Phase::Staging);
        assert_eq!(
            (resumed.row.progress(), sample.estimate(&resumed.row)),
            (None, None)
        );
    }

    #[test]
    fn new_steam_install_shows_full_file_size_and_estimates_the_compressed_transfer() {
        check_fresh_install(Target::Steam(7), OWNER);
    }

    #[test]
    fn new_epic_install_shows_full_file_size_and_estimates_the_compressed_transfer() {
        check_fresh_install(Target::Epic("ns:item:game".into()), EPIC);
    }

    fn check_fresh_install(target: Target, identity: &str) {
        let (_temp, root, games, mut source) = fixture();
        let dir = games.join(key(&target));
        source.target = target;
        fs::create_dir_all(&dir).unwrap();
        Receipt::manual(&root, identity, &source.target, &dir, true, None, None).unwrap();
        let restore = || {
            load_for(&root, source.target.store(), identity)
                .restore(&root, 87, identity, &source, "Game", Some(&games))
                .unwrap()
        };
        let mut job = restore();
        assert!(!job.row.native_update);
        let meter = crate::install::tests::progress();
        let start = Instant::now();
        let mut sample = Sample::start(start);
        meter.total.store(100 * GIB, Ordering::Relaxed);
        meter.set_download_bytes(40 * GIB);
        meter.begin_depot();
        meter.received(10 * GIB);
        meter.downloaded(10 * GIB);
        meter.advance(20 * GIB);
        sample.update(&mut job.row, &meter, start + Duration::from_secs(1));
        assert_eq!(job.row.display_counts(), (20 * GIB, 100 * GIB));
        assert_eq!(job.row.active_payload(), Some((10 * GIB, 40 * GIB)));
        assert_eq!(
            (job.row.progress(), sample.estimate(&job.row)),
            (Some(0.2), Some(3))
        );
        assert!(job.remember_pause_at(&root, true, None));
        let paused = restore();
        assert_eq!(paused.row.display_counts(), (20 * GIB, 100 * GIB));
        assert_eq!(paused.row.active_payload(), Some((10 * GIB, 40 * GIB)));
    }

    #[test]
    fn automatic_update_never_clobbers_a_receipt_or_restarts_after_a_crash() {
        let (_temp, root, games, mut s) = fixture();
        s.dir = games.join("steam-7");
        fs::create_dir_all(&s.dir).unwrap();
        fs::write(s.dir.join("settings.ini"), b"keep").unwrap();
        Receipt::new_update(&root, OWNER, &s.target, &s.dir, "old", Gate::Ready).unwrap();
        assert!(Receipt::new_update(&root, OWNER, &s.target, &s.dir, "new", Gate::Ready).is_err());
        let old = load(&root);
        assert_eq!(
            old.skip_build,
            Some(automatic::suppression(OWNER, &s.dir, "", "old"))
        );
        let job = old.restore(&root, 1, OWNER, &s, "Game", None).unwrap();
        assert_eq!(job.row.phase, Phase::Paused);
        assert!(job.background.is_none());
        assert_eq!(fs::read(s.dir.join("settings.ini")).unwrap(), b"keep");
        let mut manual =
            Receipt::manual(&root, OWNER, &s.target, &s.dir, false, Some("v5"), None).unwrap();
        assert_eq!(
            load(&root).skip_build,
            Some(automatic::suppression(OWNER, &s.dir, "", "v5"))
        );
        manual.set_pause(&root, true, None, (123, 999)).unwrap();
        assert!(Receipt::new_update(&root, OWNER, &s.target, &s.dir, "new", Gate::Ready).is_err());
        assert!(load(&root) == manual);
    }
    #[test]
    fn pending_agreement_blocks_an_update_across_restarts_without_touching_files() {
        let (_temp, root, games, mut s) = fixture();
        s.dir = games.join("steam-7");
        fs::create_dir_all(&s.dir).unwrap();
        let installed = s.dir.join("game.exe");
        fs::write(&installed, b"existing game").unwrap();
        let waiting =
            Receipt::new_update(&root, OWNER, &s.target, &s.dir, "102", Gate::Review).unwrap();
        assert!(waiting.paused && waiting.needs_review());
        let receipt = load(&root);
        assert!(receipt.matches_source(&s, &s.dir));
        assert!(!receipt.matches_source(&s, &games));
        assert!(!receipt.matches_source(
            &Launch {
                dir: PathBuf::new(),
                ..s.clone()
            },
            &s.dir
        ));
        let job = receipt
            .restore(&root, 87, OWNER, &s, "Installed", None)
            .unwrap();
        let mut queue = Queue::default();
        let row = job.row.clone();
        queue.jobs.push(job);
        assert_eq!(queue.next_job(), None);
        assert_eq!(queue.label(&row), "Условия Steam");
        assert_eq!(queue.command(&row).0, "Проверить");
        assert!(queue.can_control(&row));
        assert_eq!(
            queue.jobs[0].receipt.as_ref().unwrap().revision(),
            waiting.revision()
        );
        waiting.remove(&root).unwrap();
        assert_eq!(fs::read(installed).unwrap(), b"existing game");
    }

    #[test]
    fn requested_steam_build_survives_pause_and_old_receipts_are_readable() {
        let (_temp, root, games, source) = fixture();
        let dir = games.join("steam-7");
        fs::create_dir_all(&dir).unwrap();
        let mut saved =
            Receipt::manual(&root, OWNER, &source.target, &dir, false, Some("110"), None).unwrap();
        assert!(!saved.needs_review());
        saved.set_pause(&root, true, None, (3, 5)).unwrap();
        assert_eq!(load(&root).steam_floor, Some(110));
        let mut older = serde_json::to_value(saved).unwrap();
        older.as_object_mut().unwrap().remove("steam_floor");
        older.as_object_mut().unwrap().remove("terms_checked");
        assert!(serde_json::from_value::<Receipt>(older.clone())
            .unwrap()
            .needs_review());
        assert_eq!(
            serde_json::from_value::<Receipt>(older)
                .unwrap()
                .steam_floor,
            None
        );
    }

    #[test]
    fn legacy_steam_install_waits_for_explicit_review_without_losing_partial_files() {
        let (_temp, root, games, source) = fixture();
        let dir = games.join("steam-7");
        let stage = transaction::stage(&dir, &source.target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        fs::write(stage.join("part"), b"keep").unwrap();
        let receipt = Receipt::create(&root, OWNER, &source.target, &dir, true).unwrap();
        let mut old = serde_json::to_value(&receipt).unwrap();
        old.as_object_mut().unwrap().remove("terms_checked");
        let old: Receipt = serde_json::from_value(old).unwrap();
        old.save(&root).unwrap();
        let job = load(&root)
            .restore(&root, 87, OWNER, &source, "Game", Some(&games))
            .unwrap();
        assert_eq!(job.row.phase, Phase::Paused);
        assert!(job.receipt.unwrap().needs_review());
        assert_eq!(fs::read(stage.join("part")).unwrap(), b"keep");
    }
    #[test]
    fn a_recovered_download_can_wait_for_revised_terms_before_publication() {
        let (_temp, root, games, source) = fixture();
        let dir = games.join("steam-7");
        let stage = transaction::stage(&dir, &source.target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        fs::write(stage.join("part"), b"keep").unwrap();
        let saved = Receipt::create(&root, OWNER, &source.target, &dir, true).unwrap();
        let mut job = saved
            .restore(&root, 87, OWNER, &source, "Game", Some(&games))
            .unwrap();
        assert_eq!(job.row.phase, Phase::Queued);
        assert!(job.review_receipt().unwrap().matches_source(&source, &dir));
        job.wait_for_review(&root);
        assert_eq!(job.row.phase, Phase::Paused);
        let recovered = load(&root)
            .restore(&root, 88, OWNER, &source, "Game", Some(&games))
            .unwrap();
        assert!(recovered.review_receipt().unwrap().needs_review());
        assert_eq!(recovered.row.phase, Phase::Paused);
        assert_eq!(fs::read(stage.join("part")).unwrap(), b"keep");
    }

    #[gpui::test]
    fn restoring_waits_for_current_licenses_and_matching_epic_session(cx: &mut gpui::TestAppContext) {
        use egs_api::{api::types::account::UserData, EpicGames};
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.rt.steam.generation = 21;
            a.rt.steam.licenses_changing = true;
            assert!(!a.receipt_session_ready(Store::Steam, 21));
            a.rt.steam.licenses_changing = false;
            assert!(a.receipt_session_ready(Store::Steam, 21));

            a.rt.egs.generation = 22;
            a.rt.egs.id = EPIC.into();
            let mut user = UserData::new();
            user.account_id = Some(EPIC.into());
            let mut api = EpicGames::new();
            api.set_user_details(user);
            a.rt.egs.session = Some(Arc::new(api));
            assert!(a.receipt_session_ready(Store::Epic, 22));
            a.rt.egs.id = "different".into();
            assert!(!a.receipt_session_ready(Store::Epic, 22));
        });
    }

    #[gpui::test]
    fn pending_steam_terms_leave_restored_epic_downloads_runnable(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let (_temp, root, games, steam) = fixture();
        let epic = Launch {
            target: Target::Epic("studio:base:artifact".into()),
            ..steam.clone()
        };
        let restore = |source: &Launch, slot, id| {
            let dir = games.join(key(&source.target));
            Receipt::create(&root, id, &source.target, &dir, true)
                .unwrap()
                .restore(&root, slot, id, source, "Game", Some(&games))
                .unwrap()
        };
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            // Force a pending gate without starting a request or a download.
            a.rt.loading = true;
            a.rt.installs.jobs = vec![restore(&steam, 1, OWNER), restore(&epic, 2, EPIC)];
            a.rt.installs.hold.outside = true;
            assert!(a.take_next_job(cx).is_none());
            a.rt.installs.hold.outside = false;
            a.rt.installs.jobs[1].row.phase = Phase::Paused;
            assert!(a.take_next_job(cx).is_none());
            a.rt.installs.jobs[1].row.phase = Phase::Queued;
            let selected = a.take_next_job(cx).unwrap();
            assert_eq!(selected.row.target, epic.target);
            assert_eq!(selected.owner, 2);
            assert!(a.take_next_job(cx).is_none());
            assert_eq!(a.rt.installs.jobs.len(), 1);
            let waiting = &a.rt.installs.jobs[0];
            assert_eq!(waiting.row.target, steam.target);
            assert_eq!(waiting.row.phase, Phase::Queued);
            assert!(waiting.review_receipt().is_some());
        });
    }

    #[test]
    fn failed_pause_keeps_steam_owner_review_and_minimum_build_and_retries_the_write() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_temp, root, games, source) = fixture();
        let dir = games.join(key(&source.target));
        let receipt =
            Receipt::manual(&root, OWNER, &source.target, &dir, true, Some("110"), None).unwrap();
        let path = receipt.path(&root).unwrap();
        let mut job = receipt
            .restore(&root, 87, OWNER, &source, "Game", Some(&games))
            .unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        job.row.phase = Phase::Paused;
        assert!(!job.remember_pause_at(&root, true, None));
        let saved = job.review_receipt().unwrap();
        assert!(saved.paused && saved.belongs_to(OWNER) && !saved.belongs_to(OTHER));
        assert_eq!(saved.steam_floor, Some(110));
        assert!(saved.check(&root, &games.join("different")).is_err());
        drop(lock);
        // The worker reports the same counters once it has stopped.
        assert!(job.remember_pause_at(&root, true, None));
        assert!(load(&root).paused);
    }

    #[test]
    fn failed_resume_keeps_epic_component_selection_and_the_last_paused_receipt() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_temp, root, games, mut source) = fixture();
        let app = "ns:item:Fortnite";
        source.target = Target::Epic(app.into());
        let dir = games.join(key(&source.target));
        let mut plan = Components::tiny(app, &dir);
        plan.toggle(0);
        let choice = plan.choice().unwrap();
        let mut receipt = Receipt::manual(
            &root,
            EPIC,
            &source.target,
            &dir,
            true,
            None,
            Some(choice.clone()),
        )
        .unwrap();
        receipt
            .set_pause(&root, true, None, (5, choice.bytes()))
            .unwrap();
        let path = receipt.path(&root).unwrap();
        let mut job = receipt
            .restore(&root, 7, EPIC, &source, "Game", Some(&games))
            .unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(!job.remember_pause_at(&root, false, Some(1)));
        let active = job.receipt.as_ref().unwrap();
        assert!(!active.paused && active.belongs_to(EPIC));
        assert_eq!(active.choice.as_ref(), Some(&choice));
        drop(lock);
        let persisted = transaction::read::<Receipt>(&path).unwrap();
        assert!(persisted.paused);
        assert_eq!(persisted.choice.as_ref(), Some(&choice));
    }

    #[test]
    fn same_owner_new_session_reuses_partial_data_and_respects_pause_and_cancel() {
        let (_temp, root, games, source) = fixture();
        let dir = games.join("steam-7");
        let stage = transaction::stage(&dir, &source.target).unwrap();
        fs::create_dir_all(&stage).unwrap();
        fs::write(stage.join("file"), b"verified chunk").unwrap();
        let mut saved = Receipt::create(&root, OWNER, &source.target, &dir, true).unwrap();
        let text = fs::read_to_string(saved.path(&root).unwrap()).unwrap();
        assert!(!text.contains(OWNER) && !text.contains("DASH Games"));
        let job = load(&root)
            .restore(&root, 87, OWNER, &source, "From live library", Some(&games))
            .unwrap();
        assert_eq!(job.owner, 87);
        assert_eq!(job.row.phase, Phase::Queued);
        assert_eq!(job.dir, dir);
        assert!(job.receipt.unwrap().automatic);

        let old_snapshot = load(&root);
        saved.set_pause(&root, true, None, (51, 83)).unwrap();
        assert!(old_snapshot
            .restore(&root, 87, OWNER, &source, "Game", Some(&games))
            .is_err());
        let paused = load(&root)
            .restore(&root, 99, OWNER, &source, "Game", Some(&games))
            .unwrap();
        assert_eq!(paused.row.phase, Phase::Paused);
        assert_eq!((paused.row.done, paused.row.total), (51, 83));
        assert!(!paused.receipt.unwrap().automatic);
        saved.set_pause(&root, false, Some(1), (0, 0)).unwrap();
        assert_eq!(load(&root).order, 1);
        assert_eq!(
            load(&root)
                .restore(&root, 101, OWNER, &source, "Game", Some(&games))
                .unwrap()
                .row
                .phase,
            Phase::Queued
        );
        saved.remove(&root).unwrap();
        assert!(Receipt::for_owner(&root, &saved.owner).is_empty());
        assert_eq!(fs::read(stage.join("file")).unwrap(), b"verified chunk");
    }

    #[test]
    fn epic_component_choice_survives_pause_but_cannot_follow_a_different_game_or_path() {
        let (_temp, root, games, _) = fixture();
        let app = "ns:item:Fortnite";
        let source = Launch {
            target: Target::Epic(app.into()),
            dir: PathBuf::new(),
            bytes: 0,
        };
        let dir = games.join(key(&source.target));
        let mut plan = Components::tiny(app, &dir);
        plan.toggle(0);
        let choice = plan.choice().unwrap();
        let mut receipt = Receipt::manual(
            &root,
            EPIC,
            &source.target,
            &dir,
            true,
            None,
            Some(choice.clone()),
        )
        .unwrap();
        let queued = receipt
            .clone()
            .restore(&root, 7, EPIC, &source, "Game", Some(&games))
            .unwrap();
        assert_eq!((queued.row.done, queued.row.total), (0, choice.bytes()));
        receipt
            .set_pause(&root, true, None, (55, choice.bytes()))
            .unwrap();
        let mut rows = Receipt::for_owner(&root, &receipt.owner);
        assert_eq!(rows.len(), 1);
        let restored = rows
            .remove(0)
            .restore(&root, 7, EPIC, &source, "Game", Some(&games))
            .unwrap();
        assert!(restored.row.phase == Phase::Paused);
        assert_eq!(restored.row.total, choice.bytes());
        assert_eq!(restored.receipt.unwrap().choice.as_ref(), Some(&choice));
        for (target, path, fresh) in [
            (Target::Epic("ns:item:other".into()), dir.clone(), true),
            (source.target.clone(), games.join("different"), true),
            (source.target.clone(), dir.clone(), false),
        ] {
            assert!(Receipt::manual(
                &root,
                EPIC,
                &target,
                &path,
                fresh,
                None,
                Some(choice.clone())
            )
            .is_err());
        }
        assert!(Receipt::for_owner(&root, &receipt.owner) == [receipt]);
    }

    #[test]
    fn component_change_can_only_resume_on_the_exact_installed_generation() {
        let (_temp, root, games, _) = fixture();
        let app = "ns:item:Fortnite";
        let target = Target::Epic(app.into());
        let dir = games.join(key(&target));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&root).unwrap();
        let mut data = Components::preview_installed(app, &dir);
        data.toggle(0);
        let choice = data.choice().unwrap();
        let save = |fresh| {
            Receipt::manual(
                &root,
                EPIC,
                &target,
                &dir,
                fresh,
                None,
                Some(choice.clone()),
            )
        };
        assert!(save(false).is_err());
        let source = Launch {
            target: target.clone(),
            dir: dir.clone(),
            bytes: data.base(),
        };
        let mut record = Record {
            title: "Game".into(),
            target: target.clone(),
            directory: dir.clone(),
            entry: Entry::default(),
            version: "v1".into(),
            bytes: data.base(),
            index: "a".repeat(64),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: false,
            retained_exe: None,
            transaction: "f-12".into(),
        };
        let put = |r: &Record| {
            fs::write(
                root.join(format!("{}.json", key(&target))),
                serde_json::to_vec(r).unwrap(),
            )
            .unwrap()
        };
        put(&record);
        assert!(save(true).is_err());
        let receipt = save(false).unwrap();
        let restore = || {
            receipt
                .clone()
                .restore(&root, 7, EPIC, &source, "Game", None)
        };
        let job = restore().unwrap();
        assert_eq!(job.row.phase, Phase::Paused);
        assert_eq!(job.row.total, choice.bytes());
        assert_eq!(job.receipt.unwrap().choice.as_ref(), Some(&choice));
        record.transaction = "f-13".into();
        put(&record);
        assert!(restore().is_err());
    }

    #[test]
    fn sessions_never_adopt_another_owners_or_platforms_receipt() {
        let (_temp, root, games, source) = fixture();
        let saved =
            Receipt::create(&root, OWNER, &source.target, &games.join("steam-7"), true).unwrap();
        let other = owner_key(Store::Steam, OTHER).unwrap();
        assert!(Receipt::for_owner(&root, &other).is_empty());
        assert!(load(&root)
            .restore(&root, 1, OTHER, &source, "Other", Some(&games))
            .is_err());
        let elsewhere = folder(&root, &other).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        fs::copy(saved.path(&root).unwrap(), elsewhere.join("steam-7.queue")).unwrap();
        assert!(Receipt::for_owner(&root, &other).is_empty());
        let epic = Target::Epic("namespace:item:game".into());
        let row = Receipt::create(&root, EPIC, &epic, &games.join(key(&epic)), true).unwrap();
        assert!(row.belongs_to(EPIC) && !row.belongs_to(OWNER));
        assert_eq!(Receipt::for_owner(&root, &row.owner).len(), 1);
        assert!(Receipt::create(
            &root,
            OWNER,
            &Target::File("game.exe".into()),
            &games,
            false
        )
        .is_err());
    }

    #[test]
    fn never_autowrite_a_live_or_changed_directory() {
        let (_temp, root, games, mut source) = fixture();
        let dir = games.join("steam-7");
        Receipt::create(&root, OWNER, &source.target, &dir, true).unwrap();
        let job = load(&root)
            .restore(&root, 1, OWNER, &source, "Game", Some(&games))
            .unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("save.dat"), b"save").unwrap();
        assert!(job.receipt.unwrap().check(&root, &dir).is_err());
        let job = load(&root)
            .restore(&root, 1, OWNER, &source, "Game", Some(&games))
            .unwrap();
        assert_eq!(job.row.phase, Phase::Paused);
        assert!(load(&root)
            .restore(&root, 1, OWNER, &source, "Game", Some(&root))
            .is_err());
        source.dir = dir.clone();
        Receipt::create(&root, OWNER, &source.target, &dir, false).unwrap();
        let job = load(&root)
            .restore(&root, 1, OWNER, &source, "Game", None)
            .unwrap();
        assert_eq!(job.row.phase, Phase::Paused);
        assert_eq!(fs::read(dir.join("save.dat")).unwrap(), b"save");
    }

    #[test]
    fn interrupted_publication_and_completed_installs_block_stale_receipts() {
        let (_temp, root, games, source) = fixture();
        let dir = games.join("steam-7");
        let saved = Receipt::create(&root, OWNER, &source.target, &dir, true).unwrap();
        let pending = root.join("steam-7.txn");
        fs::write(&pending, b"in progress").unwrap();
        assert!(saved.check(&root, &dir).is_err());
        fs::remove_file(pending).unwrap();
        let record = Record {
            title: String::new(),
            target: source.target,
            directory: dir.clone(),
            entry: Entry::default(),
            version: "2".into(),
            bytes: 123,
            index: String::new(),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: false,
            retained_exe: None,
            transaction: "42".into(),
        };
        fs::write(
            root.join("steam-7.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        assert!(saved.check(&root, &dir).is_err());
    }
}
