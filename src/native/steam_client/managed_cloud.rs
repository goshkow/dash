//! A private Steam child can be closed from several paths. Collect evidence
//! for every game before releasing any of those paths, including DASH exit.
use super::{quiet, session, startup::Checkpoint, Client, Connection, Spawned};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Default)]
pub(super) struct Ledger {
    child: Option<Arc<Spawned>>,
    handoff: Option<Arc<Watch>>,
    handoff_verified: bool,
    games: HashMap<u64, Arc<Watch>>,
    uncertain: bool,
}

pub(super) struct Watch {
    boot: bool,
    root: PathBuf,
    pid: u32,
    owner: u64,
    pub(super) app: u32,
    direct: bool,
    content: Option<Checkpoint>,
    cloud: Option<Checkpoint>,
    result: OnceLock<Outcome>,
}

// The launch permit spans capture, the process handoff and registration.
// Only successful handoffs are committed. A failed spawn leaves no game.
pub(super) fn capture(client: &Client, direct: bool) {
    let Connection::Attached(pid) = client.connection else {
        return;
    };
    let watch = Watch::capture(client, pid, direct, None);
    // Close the previous group's log interval only after capturing the new
    // cursors. No file reads under the global lock or on the window thread.
    let previous = session().lock().ok().and_then(|mgr| {
        let state = &mgr.state;
        state
            .active_games
            .is_empty()
            .then(|| state.cloud.games.values().cloned().collect::<Vec<_>>())
    });
    let checked = previous.is_some_and(|group| verify_previous(&group, &watch));
    if let Ok(mut mgr) = session().lock() {
        mgr.state.cloud.handoff_verified = checked;
        mgr.state.cloud.handoff = Some(watch);
    }
}

fn verify_previous(group: &[Arc<Watch>], next: &Watch) -> bool {
    group.iter().all(|w| {
        w.pid == next.pid
            && w.owner == next.owner
            && w.root == next.root
            && w.verified(
                &group
                    .iter()
                    .filter(|p| p.app != w.app)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
    })
}

impl Ledger {
    pub(super) fn replaced(active_games: bool) -> Self {
        Self {
            uncertain: active_games,
            ..Self::default()
        }
    }

    pub(super) fn bind(&mut self, child: Spawned) {
        self.child = Some(Arc::new(child));
    }

    pub(super) fn register(&mut self, serial: u64, fresh: bool) {
        let checked = std::mem::take(&mut self.handoff_verified);
        if fresh {
            // Late writes after a previously successful check also block retirement.
            self.uncertain = !self.settled() || (!self.games.is_empty() && !checked);
            self.games.clear();
        }
        let Some(watch) = self.handoff.take() else {
            self.uncertain = true;
            return;
        };
        // Evict already-completed watches for the same app so a quick relaunch
        // within the 20s-120s cloud tail does not permanently taint the session.
        self.games
            .retain(|_, w| w.app != watch.app || w.result.get().is_none());
        if self.games.len() >= 16 || self.games.values().any(|w| w.app == watch.app) {
            self.uncertain = true;
            return;
        }
        if self.games.insert(serial, watch).is_some() {
            self.uncertain = true;
        }
    }

    pub(super) fn settled(&self) -> bool {
        !self.uncertain && self.games.values().all(|w| w.result.get().is_some())
    }

    fn peers(&self, watch: &Watch) -> Vec<Arc<Watch>> {
        self.games
            .values()
            .filter(|peer| {
                peer.app != watch.app
                    && peer.pid == watch.pid
                    && peer.owner == watch.owner
                    && peer.root == watch.root
            })
            .cloned()
            .collect()
    }

    fn peers_for(&self, serial: u64, watch: &Arc<Watch>) -> Option<Vec<Arc<Watch>>> {
        Arc::ptr_eq(self.games.get(&serial)?, watch).then(|| self.peers(watch))
    }

    pub(super) fn job(&self, serial: u64) -> Option<Job> {
        let watch = self.games.get(&serial)?;
        Some(Job {
            child: self.child.clone()?,
            watch: watch.clone(),
            serial,
        })
    }

    pub(super) fn owns_live(&self, pid: Option<u32>) -> bool {
        self.child
            .as_ref()
            .is_some_and(|child| Some(child.pid) == pid && child.alive())
    }

    pub(super) fn retiring_child(&self, pid: Option<u32>) -> Option<Arc<Spawned>> {
        self.child.as_ref().filter(|child| Some(child.pid) == pid).cloned()
    }

    pub(super) fn child_exited(&self, pid: u32) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject};
        self.child.as_ref().is_some_and(|child| {
            child.pid == pid
                && unsafe { WaitForSingleObject(child.handle.as_raw_handle(), 0) == WAIT_OBJECT_0 }
        })
    }

    #[cfg(not(any(test, feature = "previews")))]
    pub(super) fn terminate_child(&self, pid: u32) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Threading::TerminateProcess;
        let Some(child) = &self.child else {
            return false;
        };
        if child.pid != pid || !child.alive() {
            return false;
        }
        // Never reopen a numeric PID. The original process can exit between
        // checking liveness and cancellation, and a successor is never ours.
        unsafe { TerminateProcess(child.handle.as_raw_handle(), 0) != 0 }
    }

    // Called with the launch permit held, after the isolation and image checks.
    // An idle client kept warm may have been replaced since the last game.
    #[cfg(not(any(test, feature = "previews")))]
    pub(super) fn recheck(&self, root: &std::path::Path, pid: u32) -> bool {
        let Some(child) = &self.child else {
            return false;
        };
        self.settled()
            && child.pid == pid
            && child.alive()
            && self.games.values().all(|watch| {
                watch.root == root && watch.verified(&self.peers(watch)) && watch.current(child)
            })
            && quiet::explicitly_zero(r"Software\Valve\Steam", "RunningAppID")
            && child.alive()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    Uploaded,
    NoActivity,
}

#[derive(Clone, Copy)]
struct Observation {
    returned: bool,
    cloud: Option<Outcome>,
}

impl Observation {
    #[cfg(test)]
    fn read(content: &str, cloud: &str, app: u32, direct: bool) -> Self {
        Self::read_round(content, cloud, app, direct, false)
    }

    fn read_round(content: &str, cloud: &str, app: u32, direct: bool, boot: bool) -> Self {
        Self {
            returned: quiet::content_finished(content, Some(app), boot),
            cloud: if quiet::transfer_finished(cloud, app, direct) {
                Some(Outcome::Uploaded)
            } else {
                quiet::idle_scan(cloud, app).then_some(Outcome::NoActivity)
            },
        }
    }

    fn ready(self) -> Option<Outcome> {
        self.returned.then_some(self.cloud).flatten()
    }
}

// A peer cannot vouch for a conflict or transfer before its own checkpoint.
fn omit_peers(
    records: Zeroizing<String>,
    start: &Checkpoint,
    peers: &[Arc<Watch>],
    checkpoint: fn(&Watch) -> Option<&Checkpoint>,
) -> Zeroizing<String> {
    if peers.is_empty() {
        return records;
    }
    let mut kept = Zeroizing::new(String::new());
    let mut offset = 0;
    for line in records.split_inclusive('\n') {
        let id = line.split_once("] ").and_then(|(_, e)| {
            e.strip_prefix("[AppID ")
                .and_then(|s| s.split_once("] "))
                .or_else(|| {
                    e.strip_prefix("AppID ")
                        .or_else(|| e.strip_prefix("App "))?
                        .split_once(' ')
                })
                .and_then(|(id, _)| id.parse::<u32>().ok())
        });
        if !id.is_some_and(|id| {
            peers.iter().any(|peer| {
                peer.app == id && checkpoint(peer).is_some_and(|mark| mark.covers(start, offset))
            })
        }) {
            kept.push_str(line);
        }
        offset += line.len();
    }
    kept
}

impl Watch {
    // A cold registered client must prove the whole boot sequence, even if
    // opening the first checkpoint failed. Never substitute a later cursor.
    pub(super) fn capture(
        client: &Client,
        pid: u32,
        direct: bool,
        cold: Option<&Option<Checkpoint>>,
    ) -> Arc<Self> {
        let root = client.root();
        Arc::new(Self {
            root: root.to_owned(),
            pid,
            owner: client.owner,
            app: client.appid,
            direct,
            boot: cold.is_some(),
            content: cold
                .cloned()
                .unwrap_or_else(|| Checkpoint::guarded_or_missing(root, "content_log.txt")),
            cloud: Checkpoint::guarded_or_missing(root, "cloud_log.txt"),
            result: OnceLock::new(),
        })
    }

    #[cfg(test)]
    pub(super) fn completed(&self) -> bool {
        self.result.get().is_some()
    }

    pub(super) fn verified(&self, peers: &[Arc<Watch>]) -> bool {
        self.result.get().is_some_and(|expected| {
            self.observe(peers).and_then(Observation::ready).as_ref() == Some(expected)
        })
    }

    pub(super) async fn sample<F: std::future::Future<Output = bool>>(
        &self,
        progress: &mut Progress,
        peers: &[Arc<Watch>],
        elapsed: Duration,
        confirm_empty: impl FnOnce(u64, u32) -> F,
    ) -> bool {
        let Some(result) = progress.observe(self.observe(peers), elapsed) else {
            return false;
        };
        if let Some(known) = self.result.get() {
            return *known == result;
        }
        if result == Outcome::NoActivity {
            // Silence cannot prove that a late upload is impossible. Ask the
            // original account once, then reread both files after the await.
            if !confirm_empty(self.owner, self.app).await
                || self.observe(peers).and_then(Observation::ready) != Some(result)
            {
                progress.activity_or_error = true;
                return false;
            }
        }
        *self.result.get_or_init(|| result) == result
    }

    fn current(&self, child: &Spawned) -> bool {
        child.pid == self.pid
            && super::number(super::ACTIVE, "pid") == self.pid
            && super::number(super::ACTIVE, "ActiveUser") == self.owner as u32
            && child.alive()
    }

    fn observe(&self, peers: &[Arc<Watch>]) -> Option<Observation> {
        let content = self.content.as_ref()?;
        let cloud = self.cloud.as_ref()?;
        Some(Observation::read_round(
            &omit_peers(content.records_or_empty(&self.root)?, content, peers, |p| {
                p.content.as_ref()
            }),
            &omit_peers(cloud.records_or_empty(&self.root)?, cloud, peers, |p| {
                p.cloud.as_ref()
            }),
            self.app,
            self.direct,
            self.boot,
        ))
    }
}

pub(super) async fn no_storage(
    cloud: Option<&dash_cm::cloud::Cloud>,
    owner: u64,
    appid: u32,
) -> bool {
    let Some(remote) = cloud.cloned() else {
        return false;
    };
    let Some(service) = crate::accounts::service() else {
        return false;
    };
    service
        .spawn(async move { remote.confirms_no_storage(owner, appid).await })
        .await
        .unwrap_or(false)
}

pub(super) struct Job {
    child: Arc<Spawned>,
    watch: Arc<Watch>,
    serial: u64,
}

#[derive(Default)]
pub(super) struct Progress {
    previous: Option<Outcome>,
    idle_since: Option<Duration>,
    activity_or_error: bool,
}

impl Progress {
    fn observe(&mut self, sample: Option<Observation>, elapsed: Duration) -> Option<Outcome> {
        // Ignore transient None samples (partial mid-line write), but latch
        // activity_or_error on any real parsed non-idle cloud observation.
        if let Some(obs) = sample {
            if obs.cloud != Some(Outcome::NoActivity) {
                self.activity_or_error = true;
            }
        }
        let ready = sample.and_then(Observation::ready);
        let repeated = self.previous == ready;
        self.previous = ready;
        if ready == Some(Outcome::NoActivity) && !self.activity_or_error {
            let since = self.idle_since.get_or_insert(elapsed);
            return (repeated && elapsed.saturating_sub(*since) >= Duration::from_secs(8))
                .then_some(Outcome::NoActivity);
        }
        self.idle_since = None;
        (repeated && ready == Some(Outcome::Uploaded)).then_some(Outcome::Uploaded)
    }
}

impl Job {
    // Only copy the current watch handles under the session lock. A new
    // launch can be registered during any timer interval or previous read.
    fn peers(&self) -> Option<Vec<Arc<Watch>>> {
        let mgr = session().lock().ok()?;
        let ledger = &mgr.state.cloud;
        if !Arc::ptr_eq(ledger.child.as_ref()?, &self.child) {
            return None;
        }
        ledger.peers_for(self.serial, &self.watch)
    }

    pub(super) async fn finish(
        self,
        executor: gpui::BackgroundExecutor,
        cloud: Option<dash_cm::cloud::Cloud>,
    ) {
        if cfg!(any(test, feature = "previews")) {
            return;
        }
        let mut progress = Progress::default();
        let start = std::time::Instant::now();
        // Wait up to 90s for large Steam Cloud uploads before leaving Steam running.
        for _ in 0..45 {
            executor.timer(Duration::from_secs(2)).await;
            if !self.watch.current(&self.child) {
                break;
            }
            let Some(peers) = self.peers() else { break };
            if self
                .watch
                .sample(&mut progress, &peers, start.elapsed(), |owner, app| {
                    no_storage(cloud.as_ref(), owner, app)
                })
                .await
                && self.watch.current(&self.child)
            {
                return;
            }
        }
        crate::native::log("steam idle: private Cloud check inconclusive, leaving Steam running");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::steam_client::SessionState;
    use std::{fs, path::Path};

    const CONTENT: &str = concat!(
        "[t] AppID 42 state changed : Fully Installed,App Running,\n",
        "[t] AppID 42 state changed : Fully Installed,\n",
    );
    const EXIT: &str = "[t] [AppID 42] Starting sync (up,AC Exit,)\n";
    const DONE: &str = "[t] [AppID 42] Upload complete in build list\n";

    fn watch(root: &Path, app: u32) -> Arc<Watch> {
        Arc::new(Watch {
            boot: false,
            root: root.to_owned(),
            app,
            owner: 111,
            pid: 222,
            direct: true,
            content: None,
            cloud: None,
            result: OnceLock::new(),
        })
    }

    #[test]
    fn no_activity_needs_a_full_game_intact_log_and_stable_grace() {
        let outcome = |content: &str, cloud: &str, app, direct| {
            Observation::read(content, cloud, app, direct).ready()
        };
        let none = Some(Outcome::NoActivity);
        assert_eq!(outcome(CONTENT, "", 42, true), none);
        assert_eq!(outcome("", "", 42, true), None);
        assert_eq!(outcome(CONTENT, "", 43, true), None);
        let done = format!("{EXIT}{DONE}");
        let upload = outcome(CONTENT, &done, 42, true);
        assert_eq!(upload, Some(Outcome::Uploaded));
        assert_eq!(outcome(CONTENT, &done, 42, false), None);
        for log in [
            EXIT,
            DONE,
            "[t] [AppID 42] Conflict\n",
            "[t] [AppID 42] Starting sync (eval,)\n",
            "[t] [AppID 8] Starting sync (up,AC Exit,)\n",
            "[t] [AppID 7] Starting sync (down,)\n",
            &format!("{EXIT}[t] [AppID 42] Upload failed\n{DONE}"),
            &format!("{done}{EXIT}"),
        ] {
            assert_eq!(outcome(CONTENT, log, 42, true), None);
        }
    }

    #[test]
    fn no_activity_grace_starts_at_content_return_and_never_waives_a_cloud_error() {
        let running = CONTENT.split_inclusive('\n').next().unwrap();
        let waiting = Some(Observation::read(running, "", 42, true));
        let returned = Some(Observation::read(CONTENT, "", 42, true));
        let seconds = Duration::from_secs;
        let mut p = Progress::default();
        assert_eq!(p.observe(waiting, seconds(2)), None);
        for at in [4, 6, 8, 10] {
            assert_eq!(p.observe(returned, seconds(at)), None);
        }
        assert_eq!(p.observe(returned, seconds(12)), Some(Outcome::NoActivity));
        for error in [
            Some(Observation::read(
                running,
                "[t] [AppID 42] Conflict\n",
                42,
                true,
            )),
            Some(Observation::read(CONTENT, EXIT, 42, true)),
        ] {
            let mut failed = Progress::default();
            assert_eq!(failed.observe(error, seconds(2)), None);
            assert_eq!(failed.observe(returned, seconds(4)), None);
            assert_eq!(failed.observe(returned, seconds(20)), None);
        }
    }

    #[test]
    fn missing_partial_rewritten_or_rotated_cloud_is_never_an_empty_log() {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let logs = root.join("logs");
        fs::create_dir(&logs).unwrap();
        let path = logs.join("cloud_log.txt");
        assert!(Checkpoint::guarded(root, "cloud_log.txt").is_none());
        fs::write(&path, "old\n").unwrap();
        let mark = Checkpoint::guarded(root, "cloud_log.txt").unwrap();
        assert!(mark.records_or_empty(root).unwrap().is_empty());
        assert!(mark.records(root).is_none());
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"partial")
            .unwrap();
        assert!(mark.records_or_empty(root).is_none());
        fs::write(&path, "new\n").unwrap();
        assert!(mark.records_or_empty(root).is_none());
        fs::write(&path, "").unwrap();
        assert!(mark.records_or_empty(root).is_none());
        fs::rename(&path, logs.join("rotated")).unwrap();
        fs::write(&path, "old\n").unwrap();
        assert!(mark.records_or_empty(root).is_none());
    }

    #[test]
    fn timeout_blocks_idle_account_switch_and_exit_but_resumes_frozen_helpers() {
        let root = Path::new(r"C:\SyntheticSteam");
        for close in [true, false] {
            let mut s = SessionState::default();
            s.spawned(root, 222);
            s.cloud.handoff = Some(watch(root, 42));
            s.cloud.register(1, true);
            let generation = s.register(1);
            s.freeze_once(generation, [777], |_| true);
            let plan = s.unregister(1, close).unwrap();
            assert_eq!(plan.resume_pids, vec![777]);
            assert!(plan.shutdown_root.is_none());
            assert!(s.take_idle_owned().is_none());
            assert!(s.on_exit(true).shutdown_root.is_none());
            s.cloud.handoff = Some(watch(root, 45));
            s.cloud.register(2, true);
            s.register(2);
            s.cloud.games[&2].result.set(Outcome::Uploaded).unwrap();
            assert!(s.unregister(2, true).unwrap().shutdown_root.is_none());
        }
    }

    #[test]
    fn late_write_before_a_new_launch_blocks_retirement_after_handoff() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let logs = root.join("logs");
        fs::create_dir(&logs).unwrap();
        let content = logs.join("content_log.txt");
        let cloud = logs.join("cloud_log.txt");
        fs::write(&content, "").unwrap();
        fs::write(&cloud, "").unwrap();
        let mut old = watch(root, 42);
        let item = Arc::get_mut(&mut old).unwrap();
        item.content = Checkpoint::guarded(root, "content_log.txt");
        item.cloud = Checkpoint::guarded(root, "cloud_log.txt");
        fs::write(&content, CONTENT).unwrap();
        old.result.set(Outcome::NoActivity).unwrap();
        let next = watch(root, 43);
        assert!(verify_previous(std::slice::from_ref(&old), &next));
        fs::write(&cloud, EXIT).unwrap();
        let mut ledger = Ledger::default();
        ledger.games.insert(1, old.clone());
        ledger.handoff_verified = verify_previous(&[old], &next);
        assert!(!ledger.handoff_verified);
        ledger.handoff = Some(next.clone());
        ledger.register(2, true);
        next.result.set(Outcome::Uploaded).unwrap();
        assert!(!ledger.settled());
    }

    #[test]
    fn late_completion_cannot_authorize_shutdown_of_a_replacement_process() {
        let root = Path::new(r"C:\SyntheticSteam");
        let mut s = SessionState::default();
        s.spawned(root, 222);
        let old = watch(root, 42);
        s.cloud.handoff = Some(old.clone());
        s.cloud.register(1, true);
        let generation = s.register(1);
        s.spawned(root, 333);
        assert_ne!(s.session_gen, generation);
        assert!(s.take_idle_owned().is_none());
        old.result.set(Outcome::Uploaded).unwrap();
        assert!(s.unregister(1, true).unwrap().shutdown_root.is_none());
        assert!(s.on_exit(true).shutdown_root.is_none());
    }

    fn overlapping_games(conflict_before_second_launch: bool) {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let logs = root.join("logs");
        fs::create_dir(&logs).unwrap();
        let content = logs.join("content_log.txt");
        let cloud = logs.join("cloud_log.txt");
        for file in [&content, &cloud] {
            fs::write(file, "previous session\n").unwrap();
        }
        let append = |path: &Path, log: &str| {
            fs::OpenOptions::new()
                .append(true)
                .open(path)
                .unwrap()
                .write_all(log.as_bytes())
                .unwrap();
        };
        let begin = |state: &mut SessionState, serial, app| {
            let mut w = watch(root, app);
            let item = Arc::get_mut(&mut w).unwrap();
            item.content = Checkpoint::guarded(root, "content_log.txt");
            item.cloud = Checkpoint::guarded(root, "cloud_log.txt");
            state.cloud.handoff = Some(w.clone());
            state.cloud.register(serial, serial == 1);
            state.register(serial);
            w
        };
        let mut s = SessionState::default();
        s.spawned(root, 222);
        let first = begin(&mut s, 1, 42);
        append(&content, CONTENT);
        append(&cloud, EXIT);
        let initial = s.cloud.peers_for(1, &first).unwrap();
        assert!(initial.is_empty());
        if conflict_before_second_launch {
            append(&cloud, "[t] [AppID 43] Conflict\n");
        }
        // One second later, before A's first two-second poll, B launches.
        let second = begin(&mut s, 2, 43);
        assert!(s.cloud.peers_for(1, &second).is_none());
        append(&content, &CONTENT.replace("42", "43"));
        append(&cloud, &EXIT.replace("42", "43"));
        append(&cloud, DONE);
        assert_eq!(first.observe(&initial).and_then(Observation::ready), None);
        let poll = |state: &SessionState, serial, w: &Arc<Watch>| {
            w.observe(&state.cloud.peers_for(serial, w).unwrap())
        };
        assert_eq!(poll(&s, 2, &second).and_then(Observation::ready), None);
        let mut progress = Progress::default();
        assert_eq!(
            progress.observe(poll(&s, 1, &first), Duration::from_secs(2)),
            None
        );
        append(&cloud, &DONE.replace("42", "43"));
        let success = progress.observe(poll(&s, 1, &first), Duration::from_secs(4));
        if let Some(result) = success {
            first.result.set(result).unwrap();
        }
        assert_eq!(
            success,
            (!conflict_before_second_launch).then_some(Outcome::Uploaded)
        );
        assert!(s.unregister(1, true).is_none());
        assert!(!s.cloud.settled());
        assert!(s.on_exit(true).shutdown_root.is_none());
        let second_result = poll(&s, 2, &second).and_then(Observation::ready);
        assert_eq!(second_result, Some(Outcome::Uploaded));
        second.result.set(second_result.unwrap()).unwrap();
        let plan = s.unregister(2, true).unwrap();
        assert_eq!(
            plan.spawned_pid,
            (!conflict_before_second_launch).then_some(222)
        );
        assert!(s.on_exit(true).shutdown_root.is_none());
    }

    #[test]
    fn overlapping_games_each_need_their_own_result() {
        overlapping_games(false);
    }

    #[test]
    fn a_peer_cannot_absorb_a_conflict_before_its_checkpoint() {
        overlapping_games(true);
    }
}
