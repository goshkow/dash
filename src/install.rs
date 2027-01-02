//! Installs use account-owned assets. Files are staged, verified and only
//! then moved into place. A failed transfer never marks the game installed.
use crate::{
    library::{
        self,
        downloads::{LocalCheck, Phase, Transfer},
    },
    model::{Launch, Target},
    Cx, Launcher, D,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
mod automatic;
pub use automatic::UpdatePolicy;
pub(crate) mod components;
pub(crate) mod epic;
use epic::Choice;
pub(crate) use epic::Components;
mod folders;
mod grants;
mod move_files;
pub(crate) mod language;
pub(crate) mod options;
pub(crate) mod play;
pub(crate) use epic::prepare_game;
pub use folders::destinations;
mod activity;
pub(crate) mod recent;
mod resume;
mod schedule;
pub(crate) use activity::{ExternalActivity, Sample};
pub use schedule::Schedule;
mod steam;
pub(crate) use steam::public_game_info;
mod steam_protection;
mod storage;

pub(crate) fn is_local_folder(path: &Path) -> bool {
    storage::check_root(path).is_ok() && path.is_dir()
}
/// Publish replaceable metadata owned by DASH, never game files.
pub(crate) fn write_metadata(path: &Path, bytes: &[u8]) -> std::result::Result<(), &'static str> {
    transaction::write(path, bytes, true)
}
mod transaction;
use storage::{Inventory, Operation};
pub(crate) use transaction::{discard_open, rename_open};
type Result<T> = std::result::Result<T, &'static str>;
const PATH_ERROR: &str = "Недопустимый путь в данных игры";
const DISK_ERROR: &str = "Проверьте доступ и свободное место на диске";
const STOP: &str = "Загрузка приостановлена";
const NO_ENTRY: &str = "Для этой версии игры не найден поддерживаемый запуск Windows";
const BUSY: &str = "Файлы этой игры заняты. Повторите операцию, когда они освободятся.";
pub(crate) const UPDATE_INTERVAL: Duration = Duration::from_secs(1800);
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub exe: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub working: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Record {
    pub target: Target,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    title: String,
    pub directory: PathBuf,
    pub entry: Entry,
    pub version: String,
    pub bytes: u64,
    #[serde(default)]
    index: String,
    // (DLC application, depot) in the published public-branch inventory.
    // These are coverage requirements for updates, never account credentials.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    public_steam_dlc: Vec<(u32, u32)>,
    #[serde(default, skip_serializing_if = "epic::Packages::is_empty")]
    epic_packages: epic::Packages,
    #[serde(default)]
    removed: bool,
    #[serde(default)]
    retained_exe: Option<(u64, u64)>,
    #[serde(default)]
    transaction: String,
}
fn identity_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) fn key(target: &Target) -> String {
    match target {
        Target::Steam(id) => format!("steam-{id}"),
        Target::Epic(app) => format!("epic-{}", identity_hash(app.as_bytes())),
        _ => String::new(),
    }
}
pub fn registry() -> PathBuf {
    library::data_path().join("installs-v2")
}
impl Record {
    // Imported client manifests may outlive an uninstall. A modified executable
    // intentionally left behind should not make an incomplete game reappear.
    fn executable_stamp(&self) -> Option<(u64, u64)> {
        let (file, _) = self.entry.resolve(&self.directory)?;
        let meta = fs::symlink_metadata(file).ok()?;
        Some((meta.len(), meta.last_write_time()))
    }

    fn still_removed(&self) -> bool {
        self.removed
            && self
                .executable_stamp()
                .is_none_or(|stamp| Some(stamp) == self.retained_exe)
    }

    pub fn path(target: &Target) -> PathBuf {
        registry().join(format!("{}.json", key(target)))
    }
    fn encoded(&self) -> Result<Vec<u8>> {
        // Epic always supplies the launch arguments through an authenticated
        // manifest. Never persist an imported command line or exchange code.
        let mut record = self.clone();
        if matches!(record.target, Target::Epic(_)) {
            record.entry.args.clear();
        }
        serde_json::to_vec(&record).map_err(|_| PATH_ERROR)
    }

    fn save(&self, replace: bool) -> Result<()> {
        if key(&self.target).is_empty() {
            return Err(PATH_ERROR);
        }
        transaction::write(&Self::path(&self.target), &self.encoded()?, replace)
    }
    pub fn load(target: &Target) -> Option<Self> {
        let row = transaction::record(&registry(), target).ok()??;
        (!row.removed
            && row.target == *target
            && storage::check_root(&row.directory).is_ok()
            && row.directory.is_dir())
        .then_some(row)
    }

    // A completed removal can leave saves, mods and Steam's ACF behind.
    // Match the exact copy and recheck the executable on every snapshot.
    pub(crate) fn supersedes_steam_offer(root: &Path, app: u32, dir: &Path, offer: u64) -> bool {
        Self::steam_publication(root, app, dir).is_some_and(|row| {
            row.removed || (offer != 0 && row.version.parse::<u64>().is_ok_and(|v| v >= offer))
        })
    }

    fn steam_publication(root: &Path, app: u32, dir: &Path) -> Option<Self> {
        let target = Target::Steam(app);
        let row = transaction::record(root, &target).ok()??;
        if !storage::selected_folder(&row.directory, dir)
            || row.transaction.is_empty()
            || row.transaction.len() > 64
            || !row
                .transaction
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'-')
        {
            return None;
        }
        transaction::ready_at(root, &target).ok()?;
        if row.removed {
            row.entry.validate().ok()?;
            return (row.index.is_empty() && row.still_removed()).then_some(row);
        }
        if row.retained_exe.is_some() {
            return None;
        }
        // Only a published DASH index can supersede an installed copy.
        let index = storage::index_path(&row).ok()?;
        let meta = fs::symlink_metadata(root.join(index.file_name()?)).ok()?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() == 0 {
            return None;
        }
        row.entry.resolve(dir)?;
        Some(row)
    }

    #[cfg(test)]
    pub(crate) fn published_steam_build(root: &Path, app: u32, dir: &Path) -> Option<u64> {
        let row = Self::steam_publication(root, app, dir).filter(|r| !r.removed)?;
        row.version.parse::<u64>().ok().filter(|n| *n > 0)
    }
}
mod import_paths;
pub fn restore(r: &mut library::Report, recover: bool) {
    if storage::check_root(&registry()).is_err() || !registry().exists() {
        return;
    }
    // --check-library only reads the local inventory. Leave pending
    // transactions untouched until the normal signed-in library starts.
    if recover {
        #[cfg(not(any(test, feature = "previews")))]
        transaction::recover_pending(&registry());
    }
    for path in fs::read_dir(registry())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|s| s == "json"))
    {
        let Ok(record) = transaction::read::<Record>(&path) else {
            continue;
        };
        if key(&record.target).is_empty()
            || path != Record::path(&record.target)
            || storage::check_root(&record.directory).is_err()
            || !record.directory.is_dir()
        {
            continue;
        }
        let ready = transaction::ready(&record.target).is_ok();
        if matches!(&record.target, Target::Epic(_)) && (!ready || record.still_removed()) {
            // A retained executable and .egstore can outlive an uninstall.
            // Suppress only this path and only for this scan.
            r.removed_epic.insert(record.directory.clone());
        }
        if ready && import_paths::restore_record(&mut r.games, &record) {
            r.repair.insert((record.target, record.directory));
        }
    }
}

pub(crate) fn relative(value: &str) -> Result<PathBuf> {
    let path = Path::new(value);
    if value.contains(['\0', ':', '"', '?', '*', '|', '<', '>']) || path.as_os_str().is_empty() {
        return Err(PATH_ERROR);
    }
    let mut result = PathBuf::new();
    for piece in path.components() {
        match piece {
            Component::CurDir => {}
            Component::Normal(name) => {
                let text = name.to_str().ok_or(PATH_ERROR)?;
                let stem = text
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .trim_end()
                    .to_ascii_uppercase();
                if text.ends_with(['.', ' '])
                    || text.chars().any(|c| c < ' ')
                    || text.to_ascii_lowercase().starts_with(".dash-")
                    || matches!(
                        stem.as_str(),
                        "CON" | "PRN" | "NUL" | "AUX" | "CONOUT$" | "CONIN$"
                    )
                    || ((stem.starts_with("COM") || stem.starts_with("LPT"))
                        && stem.len() == 4
                        && stem.as_bytes()[3].is_ascii_digit())
                {
                    return Err(PATH_ERROR);
                }
                result.push(name);
            }
            _ => return Err(PATH_ERROR),
        }
    }
    if result.as_os_str().is_empty() {
        return Err(PATH_ERROR);
    }
    Ok(result)
}
// An existing junction must not redirect a game update into another directory.
fn checked(root: &Path, rel: &Path) -> Result<PathBuf> {
    let mut full = root.to_owned();
    for c in rel.components() {
        let Component::Normal(name) = c else {
            return Err(PATH_ERROR);
        };
        full.push(name);
        match fs::symlink_metadata(&full) {
            Ok(m) if m.file_attributes() & 0x400 != 0 => return Err(PATH_ERROR),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(DISK_ERROR),
            _ => {}
        }
    }
    Ok(full)
}
impl Entry {
    fn validate(&self) -> Result<PathBuf> {
        let exe = relative(&self.exe).map_err(|_| NO_ENTRY)?;
        if self.args.contains(['\r', '\n', '\0'])
            || !exe
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        {
            return Err(NO_ENTRY);
        }
        if !matches!(self.working.trim(), "" | ".") {
            relative(self.working.trim())?;
        }
        Ok(exe)
    }

    fn resolve(&self, dir: &Path) -> Option<(PathBuf, PathBuf)> {
        storage::check_root(dir).ok()?;
        let exe = checked(dir, &self.validate().ok()?).ok()?;
        let work = match self.working.trim() {
            "" | "." => dir.to_owned(),
            s => checked(dir, &relative(s).ok()?).ok()?,
        };
        if !exe.is_file() || !work.is_dir() {
            return None;
        }
        Some((exe, work))
    }
    // The verified Steam session remains active during handoff. Only the
    // selected game's process receives these settings, never the user's shell.
    pub(crate) fn launch_steam(
        &self,
        dir: &Path,
        extra: &str,
        lobby: Option<dash_cm::Lobby>,
        appid: u32,
        suppress_overlay: bool,
    ) -> Option<std::process::Child> {
        if matches!(appid, 0 | u32::MAX) || lobby.is_some_and(|lobby| lobby.app != appid) {
            return None;
        }
        let (exe, work) = self.resolve(dir)?;
        let mut cmd = std::process::Command::new(exe);
        cmd.current_dir(work);
        if !self.args.is_empty() {
            cmd.raw_arg(&self.args);
        }
        cmd.args(options::parse(extra).ok()?);
        if let Some(lobby) = lobby {
            // Only a live typed Steam lobby can supply this argument. Never
            // forward the message body, invite URL or a connect instruction.
            cmd.args(lobby.launch_args());
        }
        let id = appid.to_string();
        cmd.env("SteamAppId", &id)
            .env("SteamGameId", &id)
            .env("SteamEnv", "1")
            .env("SteamClientLaunch", "1");
        if suppress_overlay {
            cmd.envs(crate::native::steam_client::NO_OVERLAY_ENV.iter().copied());
        }
        cmd.spawn().ok()
    }
}
fn steam_entry(
    game: &steam_cm_protocol::ProtocolGame,
    dir: &Path,
    installed: Option<&Entry>,
) -> Option<Entry> {
    let candidates = steam::launches(&game.launch, None);
    // Two architectures can publish the same path with different arguments.
    // Preserve the installed choice when the current account still offers it.
    if let Some(entry) = installed.filter(|entry| entry.resolve(dir).is_some()) {
        if candidates.contains(entry) {
            return Some(entry.clone());
        }
        // A publisher can revise the arguments while keeping the installed
        // EXE. Prefer that path over an old x64 file outside the active depot.
        let exe = entry.validate().ok()?;
        if let Some(current) = candidates.iter().find(|row| {
            row.validate()
                .is_ok_and(|path| path.as_os_str().eq_ignore_ascii_case(exe.as_os_str()))
                && row.resolve(dir).is_some()
        }) {
            return Some(current.clone());
        }
    }
    candidates
        .into_iter()
        .find(|entry| entry.resolve(dir).is_some())
}
impl Launcher {
    pub(crate) fn needs_repair(&self, source: &Launch) -> bool {
        self.rt
            .repair
            .iter()
            .any(|(target, dir)| target == &source.target && dir == &source.dir)
    }

    pub fn account_owns(&self, target: &Target) -> bool {
        !self.rt.owners(target).is_empty()
    }
    pub(crate) fn game_entry_for(
        &self,
        source: &Launch,
        owner: u64,
        mode: Option<&str>,
    ) -> Option<Entry> {
        // Epic launch must always go through prepare_game's owner/manifest path.
        let Target::Steam(id) = &source.target else {
            return None;
        };
        transaction::ready(&source.target).ok()?;
        if self.needs_repair(source) || !self.rt.owners(&source.target).contains(&owner) {
            return None;
        }
        let account = self
            .rt
            .all_steam()
            .find(|s| s.generation == owner && s.session.is_some())?;
        let game = account.games.as_ref()?.iter().find(|g| g.appid == *id)?;
        let record = Record::load(&source.target).filter(|r| r.directory == source.dir);
        // The executable may disappear after discovery. A different launch
        // mode or an old file left in the folder must not bypass repair.
        if record
            .as_ref()
            .is_some_and(|r| !r.index.is_empty() && r.entry.resolve(&source.dir).is_none())
        {
            return None;
        }
        if let Some(id) = mode {
            return play::selected(&game.launch, &source.dir, record.as_ref(), id);
        }
        let installed = record
            .as_ref()
            .filter(|r| !r.index.is_empty())
            .map(|r| &r.entry);
        steam_entry(game, &source.dir, installed).or_else(|| {
            record
                .map(|r| r.entry)
                .filter(|entry| entry.resolve(&source.dir).is_some())
        })
    }
}
/// Preserved across the account picker. Reconfiguring an installed game must
/// never turn into an immediate update or a fresh install.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request {
    Install(Option<char>),
    Verify,
    Repair(u64),
    Components,
}

#[derive(Default)]
pub struct Queue {
    jobs: Vec<Job>,
    // Only a hidden window needs a wake-up when the last DASH download ends.
    idle_waiter: Option<async_channel::Sender<std::convert::Infallible>>,
    plan: Option<Box<components::Plan>>,
    tracker_ready: bool,
    restoring: bool,
    offers: Vec<automatic::Offer>,
    steam_updates: std::collections::HashMap<u32, (PathBuf, u64)>,
    unverified: std::collections::HashSet<Target>,
    restored: std::collections::HashSet<u64>,
    running: bool,
    resume_after: Option<Target>,
    external: Vec<Target>,
    failure: Option<(Target, String)>,
    pub(crate) steam_component_active: bool,
    updates: Vec<Transfer>,
    known: Vec<Target>,
    checked: Option<Instant>,
    checking: bool,
    version: u64,
    hold: schedule::Hold,
    active_steam: Option<Arc<Progress>>,
    active_progress: Option<Arc<Progress>>,
    activity: Sample,
}
struct Job {
    owner: u64,
    receipt: Option<resume::Receipt>,
    row: Transfer,
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    cancel: bool,
    operation: Operation,
    resume: bool,
    run_now: bool,
    // Explicit, in-memory permission for this download during the current game.
    // Never serialized into a receipt or inherited by another job.
    play_during_session: bool,
    move_files: move_files::MoveFiles,
    background: Option<automatic::Offer>,
}
impl Job {
    fn matches_source(&self, source: &Launch) -> bool {
        if source.target != self.row.target {
            return false;
        }
        match &self.operation {
            Operation::Install => source.dir == self.dir || source.dir.as_os_str().is_empty(),
            // Storage jobs keep the inventory's spelling of the confirmed folder.
            Operation::Move { .. } | Operation::Remove { .. } => {
                storage::selected_folder(&self.dir, &source.dir)
            }
        }
    }

    fn allow_manual_resume(&mut self, hold: schedule::Hold) {
        let install = self.operation == Operation::Install;
        self.play_during_session = install && hold.playing.is_some();
        self.run_now = install && hold.outside;
    }

    fn clear_manual_resume(&mut self) {
        self.play_during_session = false;
        self.run_now = false;
    }

    fn cleanup_cancelled_download(&self) {
        match &self.operation {
            Operation::Install => cleanup_cancelled_stage(&self.row.target, &self.dir, true),
            Operation::Move { root, .. } => {
                let _ = self.move_files.cleanup(&registry(), root, &self.row.target);
            }
            Operation::Remove { .. } => {}
        }
    }
}

struct Progress {
    grants: std::sync::Mutex<grants::Grants>,
    move_files: move_files::MoveFiles,
    stop: Arc<AtomicBool>,
    total: AtomicU64,
    done: AtomicU64,
    download_bytes: std::sync::OnceLock<u64>,
    downloaded: AtomicU64,
    network: AtomicU64,
    processed: AtomicU64,
    // Absolute position in the local preflight. It can include a partial
    // file which has not passed verification, never reuse it as a receipt.
    scanning: AtomicU64,
    // Snapshot the pass and both counters together when changing sources.
    local_check: std::sync::Mutex<Option<(LocalCheck, u64, u64)>>,
    // Count inventory entries rather than bytes. Small and missing files, mods
    // and retained shared files all take work but are not network transfers.
    removal: std::sync::Mutex<Option<(&'static str, u64, u64)>>,
    // processed at the start of the final verification and bytes still to read.
    apply_plan: std::sync::OnceLock<(u64, AtomicU64)>,
    fetching: AtomicBool,
    fetch_start: AtomicU64,
    staging: AtomicBool,
    // Serializes the two state transitions only. No disk or network IO.
    publish_gate: std::sync::Mutex<()>,
    backup_note: std::sync::OnceLock<String>,
    limit: Arc<steam_cdn::RateLimiter>,
}
impl Progress {
    fn removal_stage(&self, label: &'static str, count: usize) {
        *self.removal.lock().unwrap() = (count > 0).then_some((label, 0, count as u64));
    }

    fn removal_advanced(&self) {
        if let Some((_, done, total)) = self.removal.lock().unwrap().as_mut() {
            *done = (*done + 1).min(*total);
        }
    }

    fn check_position(&self, pass: LocalCheck, done: u64, total: u64) {
        *self.local_check.lock().unwrap() = (total > 0 || pass == LocalCheck::Manifest)
            .then_some((pass, done.min(total), total));
    }

    // Completion belongs to Downloads. A successful background operation
    // must not replace the current page, a launch prompt or an open dialog.
    fn completion(&self, title: &str, status: &str) -> String {
        let mut message = format!("{title} · {status}");
        if let Some(note) = self.backup_note.get() {
            message.push_str(" · ");
            message.push_str(note);
        }
        message
    }

    // Drop a stalled network future on pause, including when a client is
    // waiting on metadata, backoff or a slow body. Publication is synchronous
    // and is never interrupted by the timer.
    async fn interruptible(
        &self,
        work: impl std::future::Future<Output = Result<()>>,
    ) -> Result<()> {
        let mut work = std::pin::pin!(work);
        loop {
            self.check()?;
            if let Ok(result) = tokio::time::timeout(Duration::from_millis(80), &mut work).await {
                if result.is_err() && !self.staging.load(Ordering::Acquire) {
                    self.check()?;
                }
                return result;
            }
        }
    }

    fn transferred(&self) -> u64 {
        // Epic counts response pieces directly. Steam counts them in the CDN
        // transport, before decompressing the payload or checking its digest.
        self.network
            .load(Ordering::Relaxed)
            .saturating_add(self.limit.received())
    }

    // Missing until local reuse is known. A zero-byte plan is fully local.
    fn set_download_bytes(&self, bytes: u64) {
        let _ = self.download_bytes.set(bytes);
    }

    fn downloaded(&self, bytes: u64) {
        self.downloaded.fetch_add(bytes, Ordering::Relaxed);
    }

    fn payload(&self) -> Option<(u64, u64)> {
        let total = *self.download_bytes.get()?;
        Some((self.downloaded.load(Ordering::Relaxed).min(total), total))
    }

    fn check(&self) -> Result<()> {
        if self.stop.load(Ordering::Acquire) {
            Err(STOP)
        } else {
            Ok(())
        }
    }
    fn apply_counts(&self) -> Option<(u64, u64)> {
        let (start, planned) = self.apply_plan.get()?;
        let total = planned.load(Ordering::Relaxed);
        let done = self
            .processed
            .load(Ordering::Relaxed)
            .saturating_sub(*start);
        (total != 0).then_some((done.min(total), total))
    }

    // The publication plan is built on one worker before its first read.
    // Adding the old inventory must not reset the offset or verified bytes.
    fn reserve_apply_reads(&self, bytes: u64) -> Result<&AtomicU64> {
        let (_, total) = self
            .apply_plan
            .get_or_init(|| (self.processed.load(Ordering::Relaxed), 0.into()));
        total
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(bytes))
            .map_err(|_| PATH_ERROR)?;
        Ok(total)
    }

    fn begin_publication(&self) -> Result<()> {
        let _gate = self.publish_gate.lock().unwrap_or_else(|e| e.into_inner());
        self.check()?;
        self.staging.store(true, Ordering::Release);
        Ok(())
    }

    // Each Steam depot can be wholly local, even after a network transfer.
    fn begin_depot(&self) {
        self.fetch_start
            .store(self.transferred(), Ordering::Relaxed);
        self.fetching.store(true, Ordering::Release);
    }

    fn received(&self, bytes: u64) {
        self.network.fetch_add(bytes, Ordering::Relaxed);
        self.fetching.store(true, Ordering::Release);
    }

    fn advance(&self, bytes: u64) {
        self.processed.fetch_add(bytes, Ordering::Relaxed);
        self.verified(bytes);
    }

    // Reading an existing file can take many seconds. Count its IO as it
    // happens, but never credit the completion percentage until it matches.
    fn verified(&self, bytes: u64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
    }

    fn add(&self, size: u64, local: bool) {
        if !local {
            self.received(size);
        }
        self.advance(size);
    }
}

impl Queue {
    // Use owned jobs, not transfer rows: other launchers' downloads, update
    // offers and manually paused jobs must not keep this process alive.
    pub(crate) fn has_downloads(&self) -> bool {
        self.jobs.iter().enumerate().any(|(i, job)| {
            job.operation == Operation::Install
                && !job.cancel
                && ((self.running && i == 0) || job.row.phase == Phase::Queued)
        })
    }

    pub(crate) fn wait_for_downloads(
        &mut self,
    ) -> Option<async_channel::Receiver<std::convert::Infallible>> {
        if !self.has_downloads() {
            return None;
        }
        let (sender, receiver) = async_channel::bounded(1);
        self.idle_waiter = Some(sender);
        Some(receiver)
    }

    fn notify_if_idle(&mut self) {
        if self.idle_waiter.is_some() && !self.has_downloads() {
            self.idle_waiter = None;
        }
    }

    pub(crate) fn removal_progress(&self, t: &Transfer) -> Option<(&'static str, u64, u64)> {
        let job = self.jobs.first()?;
        if !self.running || !job.row.matches(&t.target)
            || !matches!(job.operation, Operation::Remove { .. })
        {
            return None;
        }
        *self.active_progress.as_ref()?.removal.lock().unwrap()
    }

    #[cfg(test)]
    pub(crate) fn test_removal_progress(&mut self, done: u64, total: u64) {
        let meter = tests::progress();
        *meter.removal.lock().unwrap() = Some(("Удаление файлов", done, total));
        self.active_progress = Some(meter);
    }

    pub(crate) fn set_download_limit(&self, mbps: u32) {
        if let Some(progress) = &self.active_progress {
            progress.limit.set_rate(u64::from(mbps) * 1_000_000);
        }
    }

    // Keep an interrupted fresh install eligible for normal recovery. An
    // update of existing files must be reviewed on the next launch. Respect
    // any stop already requested by the user or by the scheduler.
    pub(crate) fn stop_for_exit(&mut self) {
        if self.running
            && self.jobs[0].operation == Operation::Install
            && !self.jobs[0].cancel
            && self.request_stop() == Some(true)
        {
            let job = &mut self.jobs[0];
            job.resume = job.receipt.as_ref().is_some_and(|r| r.fresh);
        }
    }

    // None means publication already owns the files. A caller may change
    // an existing pause to a cancellation but cannot interrupt publication.
    fn request_stop(&self) -> Option<bool> {
        let _gate = self
            .active_progress
            .as_ref()
            .map(|p| p.publish_gate.lock().unwrap_or_else(|e| e.into_inner()));
        if !self.running || self.publishing() {
            return None;
        }
        Some(!self.jobs[0].stop.swap(true, Ordering::AcqRel))
    }

    // The worker can enter publication between two UI samples.
    fn publishing(&self) -> bool {
        self.running
            && (self.jobs[0].row.phase == Phase::Staging
                || self
                    .active_progress
                    .as_ref()
                    .is_some_and(|p| p.staging.load(Ordering::Acquire)))
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview_running(&mut self, row: Transfer) {
        self.running = true;
        self.jobs.push(Job {
            owner: 1,
            receipt: None,
            row,
            dir: PathBuf::new(),
            stop: Arc::default(),
            cancel: false,
            operation: Operation::Install,
            resume: false,
            run_now: false,
            play_during_session: false,
            move_files: Default::default(),
            background: None,
        });
    }
    pub fn contains(&self, target: &Target) -> bool {
        self.jobs.iter().any(|j| j.row.matches(target))
    }

    fn external_writer(&self, target: &Target) -> bool {
        self.external
            .iter()
            .any(|t| Transfer::matches_target(t, target))
    }

    fn clear_failure(&mut self, target: &Target, notice: &mut String) {
        if self
            .failure
            .take_if(|(t, _)| t == target)
            .is_some_and(|(_, text)| text == *notice)
        {
            notice.clear();
        }
    }

    fn interrupted(
        &mut self,
        mut job: Job,
        meter: &Progress,
        message: &'static str,
        notice: &mut String,
    ) {
        // A stop request can race with a failed preflight. Only an
        // acknowledged pause is eligible for an automatic restart.
        let resume = job.resume && message == STOP;
        job.row.total = meter.total.load(Ordering::Relaxed);
        job.row.done = meter.done.load(Ordering::Relaxed).min(job.row.total);
        job.row.payload = meter.payload();
        job.row.local_check = None;
        job.row.staged = None;
        job.row.speed = 0;
        job.row.logical_speed = Some(0);
        let saved = job.remember_pause(!resume, None);
        job.stop = Arc::default();
        job.resume = false;
        if message != STOP {
            crate::native::log(message);
            *notice = format!("{} · {message}", job.row.title);
            if !saved {
                notice.push_str(". ");
                notice.push_str(resume::SAVE_ERROR);
            }
            self.failure = Some((job.row.target.clone(), notice.clone()));
        } else if !saved {
            *notice = resume::SAVE_ERROR.into();
        }
        if resume {
            job.row.phase = Phase::Queued;
            // Moving one download to the front must not demote the
            // interrupted game behind the rest of the original queue.
            let slot = self
                .resume_after
                .take()
                .and_then(|target| self.jobs.iter().position(|j| j.row.target == target))
                .map_or(0, |i| i + 1);
            self.jobs.insert(slot, job);
        } else {
            job.row.phase = Phase::Paused;
            job.clear_manual_resume();
            self.jobs.push(job);
        }
    }

    // A restart or resume gets a new stop signal. A weak reference identifies
    // the attempt without keeping its worker alive while a dialog is open.
    pub(crate) fn attempt(&self, target: &Target) -> Option<(u64, std::sync::Weak<AtomicBool>)> {
        self.jobs
            .iter()
            .find(|j| !j.cancel && j.row.matches(target))
            .map(|j| (j.owner, Arc::downgrade(&j.stop)))
    }

    // Called with a fresh tracker snapshot. UI refreshes use overlay() directly.
    pub fn merge(&mut self, rows: &mut Vec<Transfer>) {
        self.tracker_ready = true;
        if self.external.iter().any(|target| {
            !rows
                .iter()
                .any(|row| row.phase != Phase::Update && row.matches(target))
        }) {
            self.restored.clear();
        }
        self.external = rows
            .iter()
            .filter(|row| row.phase != Phase::Update)
            .map(|row| row.target.clone())
            .collect();
        if self.running && self.external_writer(&self.jobs[0].row.target) {
            let job = &mut self.jobs[0];
            job.resume = false;
            job.stop.store(true, Ordering::Release);
        }
        // Keep shared Steamworks writes in the external lock set and the
        // restart guard, but never project them as a game or count their size.
        self.steam_component_active = false;
        rows.retain(|row| {
            if !row.is_steam_component() {
                return true;
            }
            self.steam_component_active |= matches!(
                row.phase,
                Phase::Waiting | Phase::Downloading | Phase::Staging | Phase::Verifying
            );
            false
        });
        self.overlay(rows);
    }
    fn overlay(&self, rows: &mut Vec<Transfer>) {
        rows.retain(|t| {
            !self.contains(&t.target)
                && !(t.phase == Phase::Update && self.known.contains(&t.target))
        });
        for row in &self.updates {
            if !self.contains(&row.target) && !rows.iter().any(|r| r.matches(&row.target)) {
                rows.push(row.clone());
            }
        }
        rows.splice(
            0..0,
            self.jobs
                .iter()
                .filter(|j| !j.cancel)
                .map(|j| j.row.clone()),
        );
    }
}
struct Install {
    target: Target,
    title: String,
    automatic: bool,
    steam_floor: Option<u64>,
    verify_files: bool,
    background: Option<automatic::Offer>,
    dir: PathBuf,
    stage: PathBuf,
    progress: Arc<Progress>,
}
impl Install {
    fn new(target: Target, dir: PathBuf, progress: Arc<Progress>) -> Result<Self> {
        storage::check_root(&dir)?;
        epic::check_write_root(&dir)?;
        steam_protection::Guard::new(&dir, None)?;
        if key(&target).is_empty() {
            return Err(PATH_ERROR);
        }
        fs::create_dir_all(&dir).map_err(|_| DISK_ERROR)?;
        let stage = transaction::stage(&dir, &target)?;
        fs::create_dir_all(&stage).map_err(|_| DISK_ERROR)?;
        Ok(Self {
            target,
            title: String::new(),
            automatic: false,
            steam_floor: None,
            verify_files: false,
            background: None,
            dir,
            stage,
            progress,
        })
    }
    fn publish(
        &self,
        paths: Vec<PathBuf>,
        entry: Entry,
        version: String,
        bytes: u64,
        payload: transaction::Payload,
        (public_steam_dlc, replaced_languages): steam::DlcChanges,
    ) -> Result<()> {
        self.progress.check()?;
        let inventory = &payload.inventory;
        let exe = entry.validate()?;
        if !inventory
            .keys()
            .any(|name| name.as_os_str().eq_ignore_ascii_case(exe.as_os_str()))
        {
            return Err(NO_ENTRY);
        }
        let previous = Record::load(&self.target).filter(|r| r.directory == self.dir);
        let baseline = previous.as_ref().and_then(|r| storage::read_index(r).ok());
        let win_key = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
        let baseline_ci: Option<std::collections::HashMap<String, &(u64, String)>> = baseline
            .as_ref()
            .map(|files| files.iter().map(|(p, v)| (win_key(p), v)).collect());
        if (self.background.is_some() || payload.epic_packages.is_change())
            && baseline.as_ref().is_none_or(|b| b.is_empty())
        {
            return Err("Сначала проверьте файлы игры в хранилище");
        }
        if let Some(record) = &previous {
            steam::require_installed_dlc(record, &public_steam_dlc, &replaced_languages)?;
            if !record.public_steam_dlc.is_empty() && baseline.is_none() {
                return Err("Не удалось проверить предыдущую установку дополнений Steam");
            }
        }
        let mut changes = Vec::with_capacity(paths.len());
        for path in paths {
            self.progress.check()?;
            let file = checked(&self.dir, &path)?;
            let existed = file.try_exists().map_err(|_| DISK_ERROR)?;
            if self.automatic && existed {
                return Err("В папке игры появились файлы. Проверьте её перед продолжением");
            }
            if existed && !file.is_file() {
                // Allow dir -> file replacement when every file under this dir
                // is in the retired set (moved to backup before incoming files).
                let all_retired = file.is_dir()
                    && baseline.as_ref().is_some_and(|old| {
                        let prefix = win_key(&path);
                        let mut any = false;
                        for old_path in old.keys() {
                            let ok = win_key(old_path);
                            if ok.starts_with(&prefix)
                                && ok.as_bytes().get(prefix.len()) == Some(&b'\\')
                            {
                                any = true;
                                if payload.inventory.contains_key(old_path) {
                                    return false;
                                }
                            }
                        }
                        any
                    });
                if !all_retired {
                    return Err(PATH_ERROR);
                }
            }
            if !checked(&self.stage, &path)?.is_file() {
                return Err(DISK_ERROR);
            }
            let original = baseline_ci
                .as_ref()
                .and_then(|files| files.get(&win_key(&path)))
                .copied()
                .cloned();
            changes.push(transaction::Change {
                original,
                incoming: Some(inventory.get(&path).ok_or(PATH_ERROR)?.clone()),
                path,
                existed: existed && file.is_file(),
            });
        }
        let mut journal =
            transaction::Journal::new(&self.target, &self.dir, Some(&self.dir), changes);
        if !self.automatic {
            journal.plan_update(baseline.as_ref(), &payload, &self.progress)?;
        }
        self.check_offer(&version)?;
        if crate::native::active(&self.dir) {
            return Err(BUSY);
        }
        let index = storage::write_index(&self.target, &self.dir, &version, inventory)?;
        self.progress.confirm_access()?;
        journal.execute(&registry(), &self.progress, |id| {
            if entry.resolve(&self.dir).is_none() {
                return Err("Файл запуска игры не найден");
            }
            let _reused = payload.lock_reused(&self.dir, &self.progress)?;
            self.check_offer(&version)?;
            self.progress.confirm_access()?;
            if let Target::Epic(app) = &self.target {
                payload.epic_packages.confirm(app, &self.dir)?;
            }
            Record {
                title: self.title.clone(),
                target: self.target.clone(),
                directory: self.dir.clone(),
                entry,
                version,
                bytes,
                index: index.clone(),
                public_steam_dlc,
                epic_packages: payload.epic_packages,
                removed: false,
                retained_exe: None,
                transaction: id.to_owned(),
            }
            .save(true)
        })?;
        if let Some(old) = previous.filter(|r| r.index != index) {
            if let Ok(path) = storage::index_path(&old) {
                let _ = fs::remove_file(path);
            }
        }
        purge_stage_dir(&self.stage);
        Ok(())
    }
}

/// Safely remove verified non-reparse, single-link files inside a DASH staging
/// directory (`.dash-*.partial`) and the staging directory itself.
pub(crate) fn purge_stage_dir(stage: &Path) {
    fn walk(dir: &Path) {
        let Ok(meta) = fs::symlink_metadata(dir) else {
            return;
        };
        if !meta.is_dir() || (meta.file_attributes() & 0x400) != 0 {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(m) = fs::symlink_metadata(&path) else {
                continue;
            };
            if (m.file_attributes() & 0x400) != 0 {
                continue;
            }
            if m.is_dir() {
                walk(&path);
                let _ = fs::remove_dir(&path);
            } else if m.is_file() {
                let _ = discard_partial(&path);
            }
        }
    }
    walk(stage);
    let _ = fs::remove_dir(stage);
}

/// Clean staging artifacts and optional chunk-layout hints after a download
/// is cancelled or uninstalled. Removes the game directory only if empty.
pub(crate) fn cleanup_cancelled_stage(target: &Target, dir: &Path, remove_empty_dir: bool) {
    if transaction::ready(target).is_err() {
        return;
    }
    if let Ok(stage) = transaction::stage(dir, target) {
        purge_stage_dir(&stage);
    }
    if remove_empty_dir {
        let _ = fs::remove_dir(dir);
    }
}
fn valid_file(path: &Path, size: u64, expected: &str, progress: &Progress) -> Result<bool> {
    matches_file(path, size, expected, Some(progress))
}
pub(crate) fn file_info(
    file: &fs::File,
) -> std::io::Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_REPARSE_POINT,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(info)
}

// Read-only attributes belong to the file, including all its hard links.
// Validate the same handle used to change attributes or delete a partial.
fn partial_attributes(path: &Path, delete: bool) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
        FILE_WRITE_ATTRIBUTES,
    };
    let access = FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | if delete { DELETE } else { 0 };
    let file = fs::File::options()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| DISK_ERROR)?;
    if file_info(&file).map_err(|_| DISK_ERROR)?.nNumberOfLinks != 1 {
        return Err(PATH_ERROR);
    }
    Ok(file)
}

pub(crate) fn discard_partial(path: &Path) -> Result<()> {
    discard_open(&partial_attributes(path, true)?)
}

pub(crate) fn clear_partial_readonly(path: &Path) -> Result<()> {
    let file = partial_attributes(path, false)?;
    transaction::clear_readonly_handle(&file);
    if file.metadata().map_err(|_| DISK_ERROR)?.permissions().readonly() {
        return Err(DISK_ERROR);
    }
    Ok(())
}

// A partial file may be updated in place. Never modify a shared hard link,
// junction or symbolic link while reusing downloaded chunks.
fn partial_file(path: &Path, writable: bool) -> Result<Option<fs::File>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let mut options = fs::OpenOptions::new();
    options
        .read(true)
        .write(writable)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) if writable && e.kind() == std::io::ErrorKind::PermissionDenied => {
            clear_partial_readonly(path)?;
            options.open(path).map_err(|_| DISK_ERROR)?
        }
        Err(_) => return Err(DISK_ERROR),
    };
    if file_info(&file).map_err(|_| DISK_ERROR)?.nNumberOfLinks != 1 {
        return Err(PATH_ERROR);
    }
    Ok(Some(file))
}
fn matches_file(
    path: &Path,
    size: u64,
    expected: &str,
    progress: Option<&Progress>,
) -> Result<bool> {
    if !path.is_file() || path.metadata().map_err(|_| DISK_ERROR)?.len() != size {
        return Ok(false);
    }
    let mut file = fs::File::open(path).map_err(|_| DISK_ERROR)?;
    matches_contents(&mut file, expected, progress)
}
fn matches_contents(
    file: &mut impl Read,
    expected: &str,
    progress: Option<&Progress>,
) -> Result<bool> {
    matches_contents_while(file, expected, progress.map(|p| &p.processed), || {
        progress.map_or(Ok(()), Progress::check)
    })
}
fn matches_contents_while(
    file: &mut impl Read,
    expected: &str,
    processed: Option<&AtomicU64>,
    mut check: impl FnMut() -> Result<()>,
) -> Result<bool> {
    use sha1::{Digest, Sha1};
    let mut hash = Sha1::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        check()?;
        let count = file.read(&mut buf).map_err(|_| DISK_ERROR)?;
        if count == 0 {
            break;
        }
        hash.update(&buf[..count]);
        if let Some(counter) = processed {
            counter.fetch_add(count as u64, Ordering::Relaxed);
        }
    }
    Ok(format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected))
}

enum Source {
    Steam(
        steam::Access,
        Arc<String>,
        Vec<steam_cm_protocol::friends::LaunchEntry>,
    ),
    Epic(String, Arc<egs_api::EpicGames>),
}
impl Launcher {
    // Both sides of asynchronous launch preparation must agree on the live
    // account, library entitlement and SDK session. The owners index alone
    // may still describe a previous catalog while accounts are refreshing.
    pub(crate) fn epic_game_session(
        &self,
        target: &Target,
        owner: Option<u64>,
        expected: Option<&Arc<egs_api::EpicGames>>,
    ) -> Result<Arc<egs_api::EpicGames>> {
        let session = self.epic_launch_access(target, owner)?
            .ok_or("Обновляем сеанс Epic Games. Повторите попытку через несколько секунд")?;
        if expected.is_some_and(|s| !Arc::ptr_eq(s, &session)) {
            return Err("Сеанс Epic Games изменился. Повторите запуск");
        }
        Ok(session)
    }

    // None means this exact, previously licensed slot is renewing. Only a
    // cancellable Play request may wait. Installs still require a live login.
    pub(crate) fn epic_launch_access(
        &self,
        target: &Target,
        owner: Option<u64>,
    ) -> Result<Option<Arc<egs_api::EpicGames>>> {
        const EXPIRED: &str = "Сеанс истёк. Подключите аккаунт в настройках";
        let owner = owner.ok_or("Войдите в аккаунт Epic Games, на котором есть эта игра")?;
        let Target::Epic(app) = target else {
            return Err(PATH_ERROR);
        };
        if !self.rt.owners(target).contains(&owner) {
            return Err("Войдите в аккаунт владельца игры");
        }
        let link = self.rt.all_epic().find(|e| e.generation == owner).ok_or(EXPIRED)?;
        let session = link.session.as_ref().ok_or(EXPIRED)?;
        let user = session.user_details();
        if link.id.is_empty() || user.account_id.as_deref() != Some(link.id.as_str()) {
            return Err(EXPIRED);
        }
        if !link.library.as_ref()
            .is_some_and(|lib| lib.id == link.id && lib.games.iter().any(|g| g.app == *app))
        {
            return Err("Epic Games не подтвердил лицензию на игру");
        }
        Ok((!link.renewal_pending(user.expires_at)?).then(|| session.clone()))
    }

    fn provider(&self, target: &Target, owner: u64) -> Result<Source> {
        const EXPIRED: &str = "Сеанс истёк. Подключите аккаунт в настройках";
        if !self.rt.owners(target).contains(&owner) {
            return Err("Войдите в аккаунт владельца игры");
        }
        match target {
            Target::Steam(id) => {
                let link = self
                    .rt
                    .all_steam()
                    .find(|s| s.generation == owner)
                    .ok_or(EXPIRED)?;
                if link.licenses_changing {
                    return Err(grants::PENDING);
                }
                let game = link
                    .games
                    .as_ref()
                    .and_then(|games| games.iter().find(|g| g.appid == *id))
                    .ok_or(EXPIRED)?;
                Ok(Source::Steam(
                    steam::Access {
                        app: *id,
                        owner: link.id.ok_or(EXPIRED)?,
                        owned_dlc: link.owned_dlc(*id),
                    },
                    link.session.clone().ok_or(EXPIRED)?,
                    game.launch.clone(),
                ))
            }
            Target::Epic(app) => self.epic_game_session(target, Some(owner), None)
                .map(|session| Source::Epic(app.clone(), session)),
            _ => Err(PATH_ERROR),
        }
    }
    pub(crate) fn repair_owner_ready(&self, target: &Target, slot: u64) -> bool {
        let ready = match target {
            Target::Steam(_) => self
                .rt
                .all_steam()
                .any(|s| s.generation == slot && !s.busy && s.connected()),
            Target::Epic(_) => self.rt.all_epic().any(|s| s.generation == slot && !s.busy),
            _ => false,
        };
        ready && self.provider(target, slot).is_ok()
    }
    fn publish_jobs(&mut self, cx: &mut Cx) {
        self.rt.installs.notify_if_idle();
        self.rt.installs.overlay(&mut self.rt.transfers);
        cx.notify();
    }
    pub(crate) fn owner_source(&self, i: usize) -> Option<(usize, &Launch)> {
        let mut sources = self.games.get(i)?.sources.iter().enumerate();
        if let Some((_, requested)) = &self.rt.accounts.pending_install {
            return sources.find(|(_, s)| s.target == requested.target && s.dir == requested.dir);
        }
        sources.next()
    }
    pub fn queue_install(&mut self, i: usize, disk: Option<char>, cx: &mut Cx) {
        self.queue_source(i, 0, disk, cx);
    }
    pub(crate) fn queue_source(&mut self, i: usize, slot: usize, disk: Option<char>, cx: &mut Cx) {
        self.queue_selection(i, slot, Request::Install(disk), None, cx);
    }

    pub(crate) fn queue_selection(
        &mut self,
        i: usize,
        slot: usize,
        request: Request,
        choice: Option<Choice>,
        cx: &mut Cx,
    ) {
        let disk = match request {
            Request::Install(disk) => disk,
            Request::Repair(_) | Request::Verify => None,
            Request::Components if self.can_change_components(i, slot) => None,
            Request::Components => {
                self.rt.accounts.chosen = None;
                self.notice("Установка изменилась. Откройте свойства игры заново");
                return;
            }
        };
        let change = request == Request::Components;
        let Some(g) = self.games.get(i) else { return };
        if self.hidden(g) {
            return;
        }
        let Some(source) = g.sources.get(slot) else {
            return;
        };
        let target = source.target.clone();
        if self.rt.installs.contains(&target) {
            return;
        }
        let repair = matches!(request, Request::Repair(_));
        if repair && (slot != 0 || !self.damaged_store_copy(g)) {
            self.rt.accounts.chosen = None;
            return;
        }
        // Check again after the owner picker or agreement. Another store's
        // copy can appear in the same folder (or a parent/child) after scan.
        if self.needs_repair(source)
            && (self.games.iter().flat_map(|game| &game.sources).any(|s| {
                s.target != target
                    && s.dir.is_absolute()
                    && automatic::overlaps(&s.dir, &source.dir)
            }) || self
                .rt
                .installs
                .jobs
                .iter()
                .any(|job| job.row.target != target && automatic::overlaps(&job.dir, &source.dir)))
        {
            self.rt.accounts.chosen = None;
            self.notice("Папка игры пересекается с другой установкой. Проверка отменена.");
            return;
        }
        let (directory, free) = if source.dir.is_absolute() {
            let free = if change {
                let Some((_, free)) = crate::native::capacity(library::drive(&source.dir)) else {
                    self.notice("Не удалось проверить место на диске с игрой");
                    return;
                };
                free
            } else {
                0
            };
            (source.dir.clone(), free)
        } else {
            let roots = destinations(&self.rt.prefs.install_folders);
            let Some((root, available)) = (match disk {
                Some(d) => roots.get(&d),
                None => roots.values().next(),
            }) else {
                self.notice("Нет доступных дисков");
                return;
            };
            (root.join(key(&target)), *available)
        };
        if self.game_files_in_use(g, &target, &directory) {
            self.rt.accounts.chosen = None;
            self.notice("Сначала закройте игру");
            return;
        }
        let Some(owner) = self.rt.preferred_owner(&target) else {
            if self.rt.owners(&target).is_empty() {
                self.request_library_access(&target, cx);
                return;
            }
            self.rt.accounts.pending_install = Some((request, source.clone()));
            self.popup = D::Owners(i);
            return;
        };
        if repair && !self.repair_owner_ready(&target, owner) {
            self.rt.accounts.chosen = None;
            self.notice("Подключите аккаунт владельца игры и повторите проверку.");
            return;
        }
        if self
            .rt
            .transfers
            .iter()
            .any(|t| t.matches(&target) && t.phase != Phase::Update)
        {
            self.notice("Дождитесь завершения загрузки в другой программе");
            return;
        }
        let title = g.title.clone();
        let fresh = source.dir.as_os_str().is_empty();
        if (fresh || change)
            && choice.is_none()
            && matches!(&target, Target::Epic(app) if epic::supports_components(app))
        {
            self.prepare_components(i, slot, owner, directory, free, cx);
            return;
        }
        if let Some(choice) = &choice {
            if change != choice.is_change()
                || (!fresh && !change)
                || !matches!(&target, Target::Epic(app) if choice.suitable(app, &directory))
            {
                self.notice("Место установки изменилось. Выберите папку заново");
                return;
            }
            if free < choice.required() {
                self.notice("На выбранном диске недостаточно места");
                return;
            }
        }
        if request == Request::Verify && fresh {
            self.notice("Папка игры изменилась. Выберите игру ещё раз.");
            return;
        }
        if self.check_agreements(
            i,
            slot,
            owner,
            crate::agreements::Operation::Install(request),
            cx,
        ) {
            return;
        }
        self.rt.accounts.chosen = None;
        let mut row = Transfer::pending(target, title, Some(library::drive(&directory)));
        row.native_update = !fresh;
        if let Some(choice) = &choice {
            row.total = choice.bytes();
        }
        row.phase = Phase::Queued;
        row.requested = None;
        let receipt = if cfg!(any(test, feature = "previews")) || self.demo {
            None
        } else {
            let Some(identity) = self.rt.identity(owner) else {
                self.notice("Войдите в аккаунт владельца игры");
                return;
            };
            match resume::Receipt::start(
                &registry(),
                &identity,
                &row.target,
                &directory,
                fresh,
                None,
                self.requested_version(&row.target, &directory, owner)
                    .as_deref(),
                choice,
                request == Request::Verify || repair,
            ) {
                Ok(receipt) => Some(receipt),
                Err(message) => {
                    self.notice(message);
                    return;
                }
            }
        };
        if self
            .rt
            .prefs
            .skipped_builds
            .remove(&key(&row.target))
            .is_some()
        {
            self.save();
        }
        self.rt.installs.jobs.push(Job {
            owner,
            receipt,
            row,
            dir: directory,
            stop: Arc::default(),
            cancel: false,
            operation: Operation::Install,
            resume: false,
            run_now: false,
            play_during_session: false,
            move_files: Default::default(),
            background: None,
        });
        self.popup = D::None;
        self.publish_jobs(cx);
        self.run_queue(cx);
    }
    pub(crate) fn resume_reviewed_install(
        &mut self,
        app: u32,
        owner: u64,
        revision: u64,
        cx: &mut Cx,
    ) {
        let target = Target::Steam(app);
        if self.rt.installs.jobs.iter().any(|j| {
            j.owner == owner
                && j.row.matches(&target)
                && j.review_receipt().is_some_and(|r| r.revision() == revision)
        }) {
            self.manage_install(&target, false, cx);
        }
    }

    pub fn manage_install(&mut self, target: &Target, cancel: bool, cx: &mut Cx) {
        let q = &self.rt.installs;
        let Some(index) = q.jobs.iter().position(|j| j.row.matches(target)) else {
            return;
        };
        // Updating an installed game retains its directory. A fresh install
        // still has an empty source directory until publication completes.
        let job = &q.jobs[index];
        if job.cancel {
            return;
        }
        if q.running && index == 0 {
            if q.request_stop().is_none() {
                return;
            }
        } else if let Some(receipt) = job.review_receipt().filter(|_| !cancel) {
            let owner = job.owner;
            let Some((i, slot)) = self.games.iter().enumerate().find_map(|(i, g)| {
                if self.hidden(g) {
                    return None;
                }
                g.sources
                    .iter()
                    .position(|s| receipt.matches_source(s, &job.dir))
                    .map(|slot| (i, slot))
            }) else {
                self.notice("Не удалось найти игру в библиотеке владельца.");
                return;
            };
            let op = crate::agreements::Operation::Resume(receipt.revision());
            if self.check_agreements(i, slot, owner, op, cx) {
                return;
            }
        }
        if cancel {
            let job = &self.rt.installs.jobs[index];
            let skip = job
                .receipt
                .as_ref()
                .and_then(|r| r.skip_build.clone())
                .or_else(|| {
                    self.rt
                        .installs
                        .offers
                        .iter()
                        .find(|o| {
                            &o.target == target && o.owner == job.owner && job.dir == o.directory
                        })
                        .map(automatic::Offer::token)
                });
            if let Some(token) = skip {
                self.rt.prefs.skipped_builds.insert(key(target), token);
                self.save();
            }
        }
        // The game can start or stop between tracker ticks and the click.
        let hold = self.hold();
        let q = &mut self.rt.installs;
        q.clear_failure(target, &mut self.rt.transfer_msg);
        let mut saved = true;
        if q.running && index == 0 {
            q.jobs[0].cancel = cancel;
            q.jobs[0].resume = false;
            q.jobs[0].clear_manual_resume();
            if cancel {
                q.jobs[0].forget_receipt();
            } else {
                saved = q.jobs[0].remember_pause(true, None);
            }
        } else if cancel {
            let mut removed = q.jobs.remove(index);
            removed.cleanup_cancelled_download();
            removed.forget_receipt();
            self.rt.transfers.retain(|t| !t.matches(target));
        } else {
            // End the previous play session before granting the explicit
            // exception, even when the click beats the next tracker tick.
            q.set_hold(hold);
            let mut j = q.jobs.remove(index);
            j.background = None; // The owner explicitly chose to resume this job.
            if let Some(r) = j.receipt.as_mut().filter(|r| r.needs_review()) {
                r.terms_checked = true;
            }
            saved = j.remember_pause(false, Some(q.priority()));
            j.allow_manual_resume(hold);
            j.row.phase = Phase::Queued;
            j.resume = false;
            j.stop = Arc::default();
            if q.running && q.jobs[0].operation == Operation::Install {
                if q.request_stop() == Some(true) {
                    q.jobs[0].resume = true;
                }
                if q.jobs[0].resume {
                    q.resume_after.get_or_insert_with(|| j.row.target.clone());
                }
            }
            q.jobs.insert(usize::from(q.running), j);
        }
        if !saved {
            self.rt.transfer_msg = resume::SAVE_ERROR.into();
        }
        self.publish_jobs(cx);
        self.run_queue(cx);
    }
    fn play_session(&self) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let rt = &self.rt;
        if !rt.prefs.pause_while_playing
            || (rt.playing.is_empty() && rt.external_games.is_empty() && rt.steam_game == 0)
        {
            return None;
        }
        // Steam can switch directly from one AppID to another between ticks.
        // Track the active set without scanning the entire library. A managed
        // game can also appear in Steam after its launcher hands off.
        let mut stamp = std::hash::DefaultHasher::new();
        if rt.playing.is_empty() {
            rt.steam_game.hash(&mut stamp);
        }
        rt.activity_generation.hash(&mut stamp);
        for uid in &rt.playing {
            uid.hash(&mut stamp);
        }
        Some(stamp.finish())
    }
    fn hold(&self) -> schedule::Hold {
        schedule::Hold {
            playing: self.play_session(),
            outside: self.rt.prefs.schedule.outside(),
        }
    }
    pub fn update_auto_pause(&mut self, cx: &mut Cx) {
        if !self.can_process_queue() {
            return;
        }
        let queue_only = self.rt.background_games.draining();
        if !queue_only {
            self.restore_downloads(cx);
        }
        let hold = self.hold();
        let queue = &mut self.rt.installs;
        if queue.hold != hold {
            queue.set_hold(hold);
            cx.notify();
        }
        // A restored tray window may have a job which just stopped for exit.
        self.start_next_job(cx);
        if !queue_only || self.rt.installs.running {
            self.queue_background_update(cx);
        }
    }
    fn take_next_job(&mut self, cx: &mut Cx) -> Option<Job> {
        let mut waiting_for_steam = false;
        loop {
            let index = self
                .rt
                .installs
                .next_job_if(|j| !waiting_for_steam || j.review_receipt().is_none())?;
            let j = &self.rt.installs.jobs[index];
            if let (Target::Steam(app), Some(_)) = (&j.row.target, j.review_receipt()) {
                // Only interrupted fresh installs auto-resume, so their
                // library source directory is still empty.
                match self.update_agreements(*app, Path::new(""), j.owner, cx) {
                    None => {
                        // Keep the original position and gate. A pending Steam
                        // lookup must not stall an independent Epic download.
                        waiting_for_steam = true;
                        continue;
                    }
                    Some(crate::agreements::Gate::Review) => {
                        let mut j = self.rt.installs.jobs.remove(index);
                        j.wait_for_review(&registry());
                        self.rt.installs.jobs.push(j);
                        self.publish_jobs(cx);
                        continue;
                    }
                    Some(crate::agreements::Gate::Ready) => {}
                }
            }
            let mut j = self.rt.installs.jobs.remove(index);
            if j.background.as_ref().is_none_or(|o| o.ready(self)) {
                return Some(j);
            }
            if !j.remember_pause(true, None) {
                self.rt.transfer_msg = resume::SAVE_ERROR.into();
            }
            j.row.phase = Phase::Paused;
            self.rt.installs.jobs.push(j);
            self.publish_jobs(cx);
        }
    }

    fn can_process_queue(&self) -> bool {
        // Continue an existing queue, including jobs temporarily held for a
        // game or a Steam agreement check. Explicit Exit always wins.
        let games = &self.rt.background_games;
        !games.draining() || (!games.exiting() && self.rt.installs.has_downloads())
    }

    fn run_queue(&mut self, cx: &mut Cx) {
        if !self.can_process_queue() {
            return;
        }
        let hold = self.hold();
        self.rt.installs.set_hold(hold);
        self.start_next_job(cx);
    }

    fn start_next_job(&mut self, cx: &mut Cx) {
        let Some(mut j) = self.take_next_job(cx) else {
            return;
        };
        let q = &mut self.rt.installs;
        let background = j.background.clone();
        j.row.phase = Phase::Verifying;
        j.row.done = 0;
        j.row.staged = None;
        j.row.local_check = None;
        j.row.payload = None;
        // The layout was already measured during Epic component selection.
        // Show that size through manifest verification, never reuse done bytes.
        j.row.total = j
            .receipt
            .as_ref()
            .and_then(|r| r.choice.as_ref())
            .map_or(0, Choice::bytes);
        j.row.speed = 0;
        j.row.logical_speed = Some(0);
        let operation = j.operation.clone();
        let completed = operation.completed();
        let owner = j.owner;
        let receipt = j.receipt.clone();
        let dir = j.dir.clone();
        let target = j.row.target.clone();
        let title = j.row.title.clone();
        let external = q.external_writer(&target);
        let language = self.rt.prefs.depot_preference(&target);
        let progress = Arc::new(Progress {
            grants: Default::default(),
            move_files: j.move_files.clone(),
            stop: j.stop.clone(),
            total: if matches!(operation, Operation::Remove { .. }) { 0 } else { j.row.total }.into(),
            done: 0.into(),
            download_bytes: Default::default(),
            downloaded: 0.into(),
            network: 0.into(),
            processed: 0.into(),
            scanning: 0.into(),
            local_check: Default::default(),
            removal: Default::default(),
            apply_plan: Default::default(),
            fetching: false.into(),
            fetch_start: 0.into(),
            staging: false.into(),
            publish_gate: Default::default(),
            backup_note: Default::default(),
            limit: Arc::new(steam_cdn::RateLimiter::new(
                u64::from(self.rt.prefs.download_mbps) * 1_000_000,
            )),
        });
        q.jobs.insert(0, j);
        q.resume_after = None;
        q.running = true;
        q.activity = Sample::start(Instant::now());
        q.active_progress = Some(progress.clone());
        let job = &self.rt.installs.jobs[0];
        let busy = external
            || !operation.matches_profile(self.rt.profile_key, self.rt.selected_profile_key())
            || !self.games.iter().any(|g| {
                g.sources.iter().any(|s| job.matches_source(s))
                    && !self.game_files_in_use(g, &target, &dir)
            });
        self.publish_jobs(cx);
        let source = self.provider(&target, owner);
        if operation == Operation::Install && matches!(&source, Ok(Source::Steam(..))) {
            self.rt.installs.active_steam = Some(progress.clone());
        }
        let identity = self.rt.identity(owner);
        let meter = progress.clone();
        let task = cx.background_executor().spawn(async move {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                transaction::ready(&target)?;
                storage::check_root(&dir)?;
                if busy || (dir.is_dir() && crate::native::active(&dir)) {
                    return Err(BUSY);
                }
                if operation != Operation::Install {
                    return storage::run(&target, &dir, operation, &progress);
                }
                let source = source?;
                if let Some(state) = &receipt {
                    if !identity.as_deref().is_some_and(|id| state.belongs_to(id)) {
                        return Err("Войдите в аккаунт владельца загрузки");
                    }
                    state.check(&registry(), &dir)?;
                }
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .map_err(|_| "Не удалось запустить загрузку")?;
                let mut install = Install::new(target, dir, progress)?;
                install.title = title;
                install.steam_floor = receipt.as_ref().and_then(|r| r.steam_floor);
                install.verify_files = receipt.as_ref().is_some_and(|r| r.verify_files);
                install.automatic = receipt.as_ref().is_some_and(|state| state.automatic);
                install.background = background;
                rt.block_on(install.progress.interruptible(async {
                    match source {
                        Source::Steam(access, token, launches) => {
                            let language = language.resolve(&install.dir);
                            steam::download(&install, access, token, launches, language).await
                        }
                        Source::Epic(app, api) => {
                            let choice = receipt.as_ref().and_then(|state| state.choice.as_ref());
                            epic::download(&install, api.as_ref().clone(), &app, choice).await
                        }
                    }
                }))
            }))
            .unwrap_or(Err("Не удалось обработать файлы игры. Повторите попытку"))
        });
        let write = self.rt.background_games.begin_write();
        cx.spawn(async move |weak, cx| {
            // Hold the window through the final receipt update, including
            // cancellation and failure.
            let _write = write;
            let mut task = std::pin::pin!(task);
            loop {
                use std::future::{poll_fn, Future};
                let mut tick =
                    std::pin::pin!(cx.background_executor().timer(Duration::from_millis(300)));
                let result = poll_fn(|c| {
                    if let std::task::Poll::Ready(r) = task.as_mut().poll(c) {
                        std::task::Poll::Ready(Some(r))
                    } else {
                        tick.as_mut().poll(c).map(|_| None)
                    }
                })
                .await;
                let done = result.is_some();
                if weak
                    .update(cx, |app, cx| {
                        let q = &mut app.rt.installs;
                        if let Some(result) = result {
                            let mut job = q.jobs.remove(0);
                            q.running = false;
                            q.active_steam = None;
                            q.active_progress = None;
                            q.activity = Sample::default();
                            app.rt.transfers.retain(|row| !row.matches(&job.row.target));
                            if result.is_ok() {
                                q.version = q.version.wrapping_add(1);
                                q.updates.retain(|r| !job.row.matches(&r.target));
                                if !q.known.contains(&job.row.target) {
                                    q.known.push(job.row.target.clone());
                                }
                                if !job.cancel {
                                    app.finish_native_transfer(&job, &meter, completed, cx);
                                } else {
                                    job.cleanup_cancelled_download();
                                }
                                job.forget_receipt();
                                app.rt.revision += 1;
                                app.sync_account(cx);
                            } else if job.cancel {
                                job.cleanup_cancelled_download();
                                job.forget_receipt();
                            } else if let Err(message) = result {
                                q.interrupted(job, &meter, message, &mut app.rt.transfer_msg);
                            }
                            app.publish_jobs(cx);
                            app.run_queue(cx);
                            return;
                        }
                        q.activity
                            .update(&mut q.jobs[0].row, &meter, Instant::now());
                        app.publish_jobs(cx);
                    })
                    .is_err()
                {
                    meter.stop.store(true, Ordering::Release);
                    return;
                }
                if done {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod launch_tests;

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn progress() -> Arc<Progress> {
        Arc::new(Progress {
            grants: Default::default(),
            move_files: Default::default(),
            stop: Arc::default(),
            done: 0.into(),
            download_bytes: Default::default(),
            downloaded: 0.into(),
            network: 0.into(),
            processed: 0.into(),
            scanning: 0.into(),
            local_check: Default::default(),
            removal: Default::default(),
            apply_plan: Default::default(),
            fetching: false.into(),
            fetch_start: 0.into(),
            total: 0.into(),
            staging: false.into(),
            publish_gate: Default::default(),
            backup_note: Default::default(),
            limit: Arc::default(),
        })
    }
    #[test]
    fn live_limit_tracks_the_running_transfer_and_can_be_removed() {
        let p = progress();
        let q = Queue {
            active_progress: Some(p.clone()),
            ..Default::default()
        };
        assert_eq!(p.limit.rate(), 0);
        q.set_download_limit(2);
        assert_eq!(p.limit.rate(), 2_000_000);
        q.set_download_limit(0);
        assert_eq!(p.limit.rate(), 0);
    }

    #[test]
    fn pause_drops_a_stalled_network_request_without_restarting_it() {
        let p = progress();
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let polls = std::cell::Cell::new(0);
                let stop = p.stop.clone();
                let request = async {
                    polls.set(polls.get() + 1);
                    stop.store(true, Ordering::Release);
                    std::future::pending::<Result<()>>().await
                };
                let result =
                    tokio::time::timeout(Duration::from_secs(2), p.interruptible(request)).await;
                assert_eq!(result.unwrap(), Err(STOP));
                assert_eq!(polls.get(), 1);
                let skipped = p
                    .interruptible(async { panic!("paused work must not start") })
                    .await;
                assert_eq!(skipped, Err(STOP));
            });
    }

    #[test]
    fn native_progress_distinguishes_local_work_network_and_final_verification() {
        let mut row = Transfer::pending(Target::Steam(42), String::new(), None);
        let p = progress();
        p.total.store(10_000, Ordering::Relaxed);
        let start = Instant::now();
        let mut sample = Sample::default();
        p.add(1000, true);
        sample.update(&mut row, &p, start);
        assert_eq!(
            (row.phase, row.speed, row.eta()),
            (Phase::Verifying, 0, None)
        );
        p.received(500);
        p.advance(3000);
        sample.update(&mut row, &p, start + Duration::from_secs(1));
        assert_eq!(
            (row.phase, row.speed, row.eta()),
            (Phase::Downloading, 500, Some(2))
        );
        // A re-downloaded chunk consumes bandwidth without advancing the files.
        p.received(200);
        sample.update(&mut row, &p, start + Duration::from_secs(2));
        assert_eq!((row.speed, row.eta()), (200, None));
        p.advance(6000);
        sample.update(&mut row, &p, start + Duration::from_millis(2100));
        assert_eq!(
            (row.phase, row.done, row.speed),
            (Phase::Verifying, 10_000, 0)
        );
        p.staging.store(true, Ordering::Release);
        sample.update(&mut row, &p, start + Duration::from_secs(3));
        assert_eq!(row.phase, Phase::Staging);
    }

    #[test]
    fn a_hash_mismatch_counts_processing_but_cannot_complete_a_file() {
        let p = progress();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("old.bin");
        fs::write(&file, vec![13u8; 780_000]).unwrap();
        assert!(!valid_file(&file, 780_000, "wrong", &p).unwrap());
        assert_eq!(p.processed.load(Ordering::Relaxed), 780_000);
        assert_eq!(p.done.load(Ordering::Relaxed), 0);
        assert_eq!(p.transferred(), 0);
    }

    #[test]
    fn resumed_file_must_not_share_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("save.dat");
        let partial = dir.path().join("partial");
        fs::write(&live, b"save").unwrap();
        fs::hard_link(&live, &partial).unwrap();
        assert!(partial_file(&partial, true).is_err());
        assert!(partial_file(&partial, false).is_err());
        assert_eq!(fs::read(live).unwrap(), b"save");
    }

    #[test]
    fn readonly_partial_preserves_shared_attributes_on_resume_and_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let stage = dir.path().join("stage");
        fs::create_dir(&stage).unwrap();
        let live = dir.path().join("save.dat");
        let partial = stage.join("file");
        fs::write(&live, b"save").unwrap();
        fs::hard_link(&live, &partial).unwrap();
        let mut permissions = fs::metadata(&live).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&live, permissions.clone()).unwrap();

        assert!(partial_file(&partial, true).is_err());
        assert!(fs::metadata(&live).unwrap().permissions().readonly());
        assert!(discard_partial(&partial).is_err());
        purge_stage_dir(&stage);
        assert!(fs::metadata(&live).unwrap().permissions().readonly());
        assert_eq!(fs::read(&partial).unwrap(), b"save");

        permissions.set_readonly(false);
        fs::set_permissions(&live, permissions.clone()).unwrap();
        fs::remove_file(&partial).unwrap();
        fs::write(&partial, b"data").unwrap();
        permissions.set_readonly(true);
        fs::set_permissions(&partial, permissions).unwrap();
        partial_file(&partial, true)
            .unwrap()
            .unwrap()
            .write_all(b"game")
            .unwrap();
        assert_eq!(fs::read(&partial).unwrap(), b"game");
        purge_stage_dir(&stage);
        assert!(!stage.exists());
        assert_eq!(fs::read(&live).unwrap(), b"save");
    }

    #[test]
    fn manifest_paths_are_contained() {
        for value in [
            r"..\windows\fail",
            r"D:\other",
            r"\\server\share",
            r"game.exe:foo",
            r"folder\aux.bat",
            "..",
            "nul",
            "bin/..",
            "/test",
            "game.",
        ] {
            assert!(relative(value).is_err(), "{value}")
        }
        assert_eq!(
            relative(r".\dir\file.exe").unwrap(),
            PathBuf::from("dir/file.exe")
        );
    }
    #[test]
    fn missing_launch_entry_fails_before_publication() {
        let dir = tempfile::tempdir().unwrap();
        let job = Install::new(Target::Steam(7), dir.path().to_owned(), progress()).unwrap();
        fs::write(job.dir.join("game"), b"before").unwrap();
        fs::write(job.stage.join("game"), b"after").unwrap();
        let result = job.publish(
            vec!["game".into(), "missing".into()],
            Entry::default(),
            "42".into(),
            5,
            transaction::Payload::default(),
            Default::default(),
        );
        assert_eq!(result, Err(NO_ENTRY));
        assert_eq!(fs::read(job.dir.join("game")).unwrap(), b"before");
        assert_eq!(fs::read(job.stage.join("game")).unwrap(), b"after");
    }
    #[test]
    fn reserved_staging_names_and_nonlocal_install_roots_are_refused() {
        assert!(relative(".DASH-backup-7/config").is_err());
        assert!(relative(r"dir\.dash-steam-7.partial\game.exe").is_err());
        assert!(storage::check_root(Path::new(r"\\host\share\game")).is_err());
        assert!(storage::check_root(Path::new(r"C:\Games\..\other")).is_err());
        assert!(storage::check_root(Path::new(r"C:\")).is_err());
        let game = tempfile::tempdir().unwrap();
        assert!(storage::check_root(game.path()).is_ok());
    }
    #[test]
    fn preserved_executable_does_not_resurrect_a_removed_game() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("game.exe");
        let mut record = Record {
            title: String::new(),
            target: Target::Steam(7),
            directory: dir.path().to_owned(),
            entry: Entry {
                exe: "game.exe".into(),
                ..Default::default()
            },
            version: "2".into(),
            bytes: 7,
            index: String::new(),
            public_steam_dlc: vec![],
            epic_packages: Default::default(),
            removed: true,
            retained_exe: None,
            transaction: String::new(),
        };
        assert!(record.still_removed());
        fs::write(&file, b"modified").unwrap();
        record.retained_exe = record.executable_stamp();
        assert!(record.still_removed());
        fs::write(&file, b"reinstalled game").unwrap();
        assert!(!record.still_removed());
    }
    #[test]
    fn relogin_only_migrates_the_same_owner_and_platform() {
        use crate::model::Store::{Epic, Steam};
        let make = |owner: u64, app| Job {
            owner,
            receipt: None,
            row: Transfer::pending(Target::Steam(app), "Game".into(), Some('C')),
            dir: PathBuf::new(),
            stop: Arc::default(),
            cancel: false,
            operation: Operation::Install,
            resume: false,
            run_now: false,
            play_during_session: false,
            move_files: Default::default(),
            background: None,
        };
        let mut q = Queue {
            running: true,
            jobs: vec![make(10, 7), make(20, 8), make(10, 9)],
            ..Default::default()
        };
        q.jobs[2].row.phase = Phase::Paused;
        q.migrate_owner((10, Steam, "123"), (20, Steam, "456"));
        q.migrate_owner((10, Steam, "123"), (30, Epic, "123"));
        assert_eq!(q.jobs[0].owner, 10);
        q.migrate_owner((10, Steam, "123"), (30, Steam, "123"));
        assert_eq!(q.jobs[0].owner, 30);
        assert_eq!(q.jobs[1].owner, 20);
        assert_eq!(q.jobs[2].owner, 30);
        assert_eq!(q.jobs[2].row.phase, Phase::Paused);
        q.stop_owner(10);
        assert!(!q.jobs[0].stop.load(Ordering::Acquire));
        q.stop_owner(30);
        assert!(q.jobs[0].stop.load(Ordering::Acquire));
        assert_eq!(q.jobs.len(), 2);
        assert_eq!(q.jobs[1].owner, 20);
    }
    #[test]
    fn shared_steam_components_do_not_displace_or_count_as_games() {
        let mut q = Queue::default();
        let mut component = Transfer::pending(Target::Steam(228980), "Shared".into(), Some('C'));
        let mut rust = Transfer::pending(Target::Steam(252490), "Rust".into(), Some('D'));
        rust.phase = Phase::Downloading;
        rust.total = 148345344;
        let epic = Transfer::pending(Target::Epic("228980".into()), "Shared".into(), None);
        for phase in [Phase::Waiting, Phase::Downloading, Phase::Verifying, Phase::Staging, Phase::Paused] {
            component.phase = phase;
            let mut rows = vec![component.clone(), rust.clone(), epic.clone()];
            q.merge(&mut rows);
            assert!(q.external.contains(&component.target));
            assert_eq!(q.steam_component_active, phase != Phase::Paused);
            assert_eq!(rows, [rust.clone(), epic.clone()]);
        }
        component.phase = Phase::Update;
        let mut rows = vec![component];
        q.merge(&mut rows);
        assert!(rows.is_empty() && q.external.is_empty() && !q.steam_component_active);
    }
    #[test]
    fn queued_storage_rechecks_the_same_copy_with_different_casing() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Installed");
        let other = root.path().join("Other");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&other).unwrap();
        let mut queue = Queue::default();
        for remove in [false, true] {
            let row = queue.test_queued_storage(remove);
            let job = &mut queue.jobs[0];
            job.dir = dir.clone();
            let mut source = Launch {
                target: row.target,
                dir: root.path().join("iNsTaLlEd"),
                bytes: 0,
            };
            assert!(job.matches_source(&source));
            source.target = Target::Steam(99);
            assert!(!job.matches_source(&source));
            source.target = job.row.target.clone();
            source.dir = other.clone();
            assert!(!job.matches_source(&source));
            source.dir.clear();
            assert!(!job.matches_source(&source));
            job.operation = Operation::Install;
            assert!(job.matches_source(&source));
            source.dir = root.path().join("iNsTaLlEd");
            assert!(!job.matches_source(&source));
            source.dir = dir.clone();
            assert!(job.matches_source(&source));
        }
    }
    #[test]
    fn newly_detected_external_writer_stops_the_queued_install() {
        let mut row = Transfer::pending(Target::Steam(7), "Game".into(), Some('C'));
        row.phase = Phase::Downloading;
        let mut q = Queue::default();
        q.running = true;
        q.jobs.push(Job {
            owner: 42,
            receipt: None,
            dir: "C:\\Games\\Game".into(),
            row: row.clone(),
            stop: Arc::default(),
            cancel: false,
            operation: Operation::Install,
            resume: false,
            run_now: false,
            play_during_session: false,
            move_files: Default::default(),
            background: None,
        });
        q.overlay(&mut vec![]);
        assert!(!q.jobs[0].stop.load(Ordering::Acquire));
        row.phase = Phase::Update;
        q.merge(&mut vec![row.clone()]);
        assert!(!q.jobs[0].stop.load(Ordering::Acquire));
        row.phase = Phase::Downloading;
        q.merge(&mut vec![row]);
        assert!(q.jobs[0].stop.load(Ordering::Acquire));
        assert!(!q.jobs[0].resume);
    }
    #[test]
    fn identical_files_are_reusable_but_corrupt_files_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("data");
        let p = progress();
        let hash = "a9993e364706816aba3e25717850c26c9cd0d89d";
        fs::write(&file, b"abc").unwrap();
        assert!(valid_file(&file, 3, hash, &p).unwrap());
        fs::write(&file, b"abd").unwrap();
        assert!(!valid_file(&file, 3, hash, &p).unwrap());
        p.stop.store(true, Ordering::Release);
        assert_eq!(valid_file(&file, 3, hash, &p), Err(STOP));
    }
}

impl Queue {
    fn migrate_owner(
        &mut self,
        old: (u64, crate::model::Store, &str),
        new: (u64, crate::model::Store, &str),
    ) {
        let (old_slot, store, old_id) = old;
        let (new_slot, new_store, new_id) = new;
        if old_slot == new_slot
            || store != new_store
            || old_id.is_empty()
            || !old_id.eq_ignore_ascii_case(new_id)
        {
            return;
        }
        for job in &mut self.jobs {
            if job.owner == old_slot
                && job.operation == Operation::Install
                && !job.cancel
                && job.row.target.store() == store
                && job.receipt.as_ref().is_none_or(|r| r.belongs_to(new_id))
            {
                // The worker retains the authenticated session it started
                // with. Future attempts and sign-out follow the new slot.
                job.owner = new_slot;
                if let Some(o) = &mut job.background {
                    o.owner = new_slot;
                }
            }
        }
        self.restored.remove(&old_slot);
        self.restored.remove(&new_slot);
    }

    pub(crate) fn stop_other_profile_removals(&mut self, profile: u64) {
        let mut active = self.running;
        self.jobs.retain_mut(|j| {
            let running = std::mem::take(&mut active);
            if j.operation.matches_profile(profile, profile) {
                return true;
            }
            if running {
                j.cancel = true;
                j.stop.store(true, Ordering::Release);
            }
            running
        });
    }

    pub fn stop_owner(&mut self, slot: u64) {
        let mut active = self.running;
        self.jobs.retain_mut(|j| {
            let running = std::mem::take(&mut active);
            if j.operation != Operation::Install || j.owner != slot {
                return true;
            }
            j.forget_receipt();
            if running {
                j.cancel = true;
                j.resume = false;
                j.stop.store(true, Ordering::Release);
            } else {
                cleanup_cancelled_stage(&j.row.target, &j.dir, true);
            }
            running
        });
        self.notify_if_idle();
    }
    pub fn report_applied(&mut self) {
        self.restored.clear();
    }
    pub fn invalidate(&mut self) {
        self.report_applied();
        self.checked = None;
        self.version = self.version.wrapping_add(1);
        self.offers.clear();
        self.steam_updates.clear();
        self.unverified.clear();
        self.known.clear();
        self.updates.clear();
    }
}
impl Launcher {
    pub fn migrate_install_owner(&mut self, old_slot: u64, new_slot: u64) {
        use crate::model::Store;
        let identity = |slot: u64| {
            self.rt
                .all_steam()
                .find(|a| a.generation == slot)
                .and_then(|a| {
                    a.id.filter(|id| *id != 0)
                        .map(|id| (Store::Steam, id.to_string()))
                })
                .or_else(|| {
                    self.rt
                        .all_epic()
                        .find(|a| a.generation == slot && !a.id.is_empty())
                        .map(|a| (Store::Epic, a.id.clone()))
                })
        };
        if let (Some((from, old)), Some((to, new))) = (identity(old_slot), identity(new_slot)) {
            self.rt
                .installs
                .migrate_owner((old_slot, from, &old), (new_slot, to, &new));
        }
    }

    pub fn stop_install_owner(&mut self, slot: u64) {
        let queue = &mut self.rt.installs;
        self.rt.transfers.retain(|row| {
            !queue.jobs.iter().any(|j| {
                j.operation == Operation::Install && j.owner == slot && j.row.matches(&row.target)
            })
        });
        self.rt.transfer_msg.clear();
        queue.stop_owner(slot);
    }

    pub(crate) fn owner_steam_build(&self, appid: u32) -> Option<u64> {
        let owner = self.rt.preferred_owner(&Target::Steam(appid))?;
        let profile = self
            .rt
            .all_steam()
            .find(|s| s.generation == owner && s.has_recent_pics())?;
        profile
            .games
            .as_ref()?
            .iter()
            .find(|g| g.appid == appid)?
            .public_build_id
    }

    pub fn check_installs(&mut self, force: bool, cx: &mut Cx) {
        self.restore_downloads(cx);
        if (!force && self.rt.prefs.disable_update_scan)
            || cfg!(any(test, feature = "previews"))
            || self.demo
            || self.rt.installs.checking
            || (!force
                && self
                    .rt
                    .installs
                    .checked
                    .is_some_and(|t| t.elapsed() < UPDATE_INTERVAL))
        {
            return;
        }
        let mut work = vec![];
        let mut ids = vec![];
        for game in self.games.iter().filter(|g| self.public_game(g)) {
            for s in &game.sources {
                if !s.dir.is_absolute()
                    || !self.account_owns(&s.target)
                    || self.rt.installs.contains(&s.target)
                {
                    continue;
                }
                let owner = self.rt.update_owner(&s.target);
                let steam = if let Target::Steam(id) = &s.target {
                    ids.push(*id);
                    self.rt
                        .all_steam()
                        .find(|p| Some(p.generation) == owner)
                        .and_then(|p| p.games.clone())
                } else {
                    None
                };
                work.push((s.clone(), game.title.clone(), owner, steam));
            }
        }
        if work.is_empty() {
            return;
        }
        self.rt.installs.checking = true;
        let generation = self.rt.installs.version;
        // A slow public Steam lookup must not block local imports or Epic updates.
        let builds = cx.background_executor().spawn(async move {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()
                .and_then(|rt| {
                    rt.block_on(async {
                        tokio::time::timeout(Duration::from_secs(45), steam::public_builds(ids))
                            .await
                            .ok()
                    })
                })
                .unwrap_or_default()
        });
        let task = cx.background_executor().spawn(async move {
            let mut installed = vec![];
            let mut imports = vec![];
            for (s, title, owner, steam) in work {
                if !is_local_folder(&s.dir) || transaction::ready(&s.target).is_err() {
                    continue;
                }
                let Ok(stored) = transaction::record(&registry(), &s.target) else {
                    continue;
                };
                let existing = stored
                    .as_ref()
                    .filter(|r| !r.removed && r.directory == s.dir);
                let local = || {
                    let (entry, version) = match &s.target {
                        Target::Steam(id) => {
                            let game = steam.as_ref()?.iter().find(|g| g.appid == *id)?;
                            (
                                steam_entry(game, &s.dir, None)?,
                                library::installed_build(&s.dir, *id)?,
                            )
                        }
                        Target::Epic(app) => epic::local_entry(app, &s.dir)?,
                        _ => return None,
                    };
                    entry.resolve(&s.dir)?;
                    Some(Record {
                        title: title.clone(),
                        target: s.target.clone(),
                        directory: s.dir.clone(),
                        entry,
                        version,
                        bytes: s.bytes,
                        index: String::new(),
                        public_steam_dlc: vec![],
                        epic_packages: Default::default(),
                        removed: false,
                        retained_exe: None,
                        transaction: String::new(),
                    })
                };
                let revision = existing
                    .filter(|r| !r.index.is_empty() && !r.transaction.is_empty())
                    .map(|r| (r.transaction.clone(), automatic::scan_external(r)));
                let version = if let Some(r) = existing.filter(|r| !r.index.is_empty()) {
                    r.version.clone()
                } else if let Some(record) = local() {
                    let version = record.version.clone();
                    if let Some(import) = import_paths::Import::plan(record, owner, stored.as_ref())
                    {
                        imports.push(import);
                    }
                    version
                } else if let Some(r) = existing {
                    r.version.clone()
                } else {
                    continue;
                };
                installed.push(automatic::Scan {
                    source: s,
                    title,
                    owner,
                    version,
                    revision,
                });
            }
            (installed, imports)
        });
        cx.spawn(async move |weak, cx| {
            let (installed, mut imports) = task.await;
            let Ok(true) = weak.update(cx, |app, cx| {
                if app.rt.installs.version != generation {
                    app.rt.installs.checking = false;
                    app.check_installs(false, cx);
                    return false;
                }
                imports.retain(|import| {
                    let r = &import.record;
                    !app.rt.installs.contains(&r.target)
                        && !app.rt.installs.external_writer(&r.target)
                        && app.rt.update_owner(&r.target) == Some(import.owner)
                        && app.games.iter().any(|g| {
                            app.public_game(g)
                                && g.sources
                                    .iter()
                                    .any(|s| s.target == r.target && s.dir == r.directory)
                        })
                });
                if !imports.is_empty() {
                    cx.background_executor()
                        .spawn(async move {
                            for import in imports {
                                let _ = import.commit(&registry());
                            }
                        })
                        .detach();
                }
                app.apply_scans(&installed, &Default::default(), cx);
                true
            }) else {
                return;
            };
            let public = builds.await;
            let _ = weak.update(cx, |app, cx| {
                app.rt.installs.checking = false;
                if app.rt.installs.version != generation {
                    app.check_installs(false, cx);
                    return;
                }
                app.rt.installs.checked = Some(Instant::now());
                if !public.is_empty() {
                    app.apply_scans(&installed, &public, cx);
                }
            });
        })
        .detach();
    }
}
