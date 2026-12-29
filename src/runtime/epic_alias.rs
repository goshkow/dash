//! An Epic publisher may put a GUID in BuildPatch instead of the store
//! artifact. Bind it only after the current owner's asset API confirms the
//! exact manifest. This is a presence hint, never a grant or an import record.
use super::{Cx, Game, Instant, Launcher, Report, Target};
use crate::{
    install::epic,
    library::{self, EpicProbe},
};
use egs_api::EpicGames;
use std::sync::{Arc, OnceLock, Weak};

pub(super) struct Check {
    probe: EpicProbe,
    owner: u64,
    login: Weak<EpicGames>,
    result: Arc<OnceLock<bool>>,
    started: Instant,
}

impl Check {
    fn valid(&self, owner: u64, login: &Arc<EpicGames>, probe: &EpicProbe) -> bool {
        self.owner == owner
            && self.login.as_ptr() == Arc::as_ptr(login)
            && same_manifest(&self.probe, probe)
            && (self.result.get() == Some(&true) || self.started.elapsed().as_secs() < 300)
    }
}

// Size estimates may change when a directory scan exhausts its budget.
fn same_manifest(a: &EpicProbe, b: &EpicProbe) -> bool {
    a.app == b.app
        && a.uid == b.uid
        && a.dir == b.dir
        && a.manifest == b.manifest
        && a.digest == b.digest
        && a.version == b.version
}

fn attach(games: &mut [Game], probe: &EpicProbe) -> bool {
    let target = Target::Epic(probe.app.clone());
    if !probe.dir.is_absolute()
        || games
            .iter()
            .flat_map(|g| &g.sources)
            .any(|s| s.dir == probe.dir || (s.target == target && !s.dir.as_os_str().is_empty()))
    {
        return false;
    }
    let Some(game) = games.iter_mut().find(|g| g.owned && g.uid == probe.uid) else {
        return false;
    };
    let Some(slot) = game.sources.iter_mut().find(|s| s.target == target) else {
        return false;
    };
    slot.dir = probe.dir.clone();
    slot.bytes = probe.bytes;
    let first = game
        .sources
        .iter()
        .position(|s| s.dir.is_absolute())
        .unwrap_or_default();
    library::select(game, first);
    true
}

impl Launcher {
    fn alias_session(&self, probe: &EpicProbe) -> Option<(u64, Arc<EpicGames>)> {
        let target = Target::Epic(probe.app.clone());
        if self.rt.installs.contains(&target) {
            return None;
        }
        self.rt
            .epic_probe_owners(&target)
            .into_iter()
            .find_map(|slot| {
                let account = self.rt.all_epic().find(|a| a.generation == slot)?;
                if !account.grant_catalog_ready()
                    || !account
                        .library
                        .as_ref()?
                        .games
                        .iter()
                        .any(|g| g.app == probe.app && g.version == probe.version)
                {
                    return None;
                }
                let api = self.epic_game_session(&target, Some(slot), None).ok()?;
                Some((slot, api))
            })
    }

    pub(super) fn apply_scanned_library(&mut self, mut report: Report, cx: &mut Cx) {
        let mut old = std::mem::take(&mut self.rt.epic_aliases);
        let mut work = Vec::new();
        for probe in std::mem::take(&mut report.epic_probes) {
            let Some((owner, login)) = self.alias_session(&probe) else {
                continue;
            };
            let check = if let Some(i) = old
                .iter()
                .position(|item| item.valid(owner, &login, &probe))
            {
                let check = old.swap_remove(i);
                if check.result.get() == Some(&true) {
                    attach(&mut report.games, &probe);
                }
                check
            } else {
                let result = Arc::new(OnceLock::new());
                work.push((probe.clone(), result.clone()));
                Check {
                    probe,
                    owner,
                    login: Arc::downgrade(&login),
                    result,
                    started: Instant::now(),
                }
            };
            self.rt.epic_aliases.push(check);
        }
        self.apply_report(report);
        if work.is_empty() {
            return;
        }
        // Never block the first paint. Keep at most one metadata request in
        // flight for this scan. A newer scan can reuse the same pending result.
        cx.spawn(async move |weak, cx| {
            // Retry only transient failures, without keeping any session
            // alive across the delay. Revalidate the user and scan each time.
            const RETRIES: [u64; 3] = [0, 15, 60];
            for (attempt, delay) in RETRIES.into_iter().enumerate() {
                if work.is_empty() {
                    break;
                }
                if delay != 0 {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(delay))
                        .await;
                }
                for (probe, result) in std::mem::take(&mut work) {
                    let Ok(Some(api)) = weak.update(cx, |app, _| {
                        let check = app
                            .rt
                            .epic_aliases
                            .iter()
                            .find(|c| Arc::ptr_eq(&c.result, &result))?;
                        let (owner, api) = app.alias_session(&probe)?;
                        check.valid(owner, &api, &probe).then_some(api)
                    }) else {
                        let _ = result.set(false);
                        continue;
                    };
                    let (outcome, probe) = cx
                        .background_executor()
                        .spawn(async move { (epic::confirm_alias(&api, &probe), probe) })
                        .await;
                    if outcome.is_none() && attempt + 1 < RETRIES.len() {
                        work.push((probe, result));
                        continue;
                    }
                    let confirmed = outcome == Some(true);
                    let _ = weak.update(cx, |app, _| {
                        let accepted = confirmed
                            && app
                                .rt
                                .epic_aliases
                                .iter()
                                .find(|c| Arc::ptr_eq(&c.result, &result))
                                .is_some_and(|c| {
                                    app.alias_session(&c.probe)
                                        .is_some_and(|(owner, api)| c.valid(owner, &api, &c.probe))
                                });
                        let _ = result.set(accepted);
                        if accepted {
                            // Rescan before publication: ownership, bytes, ignored
                            // installs and duplicate directories may all have changed.
                            app.rt.fingerprint = 0;
                            app.rt.wake_current_library();
                        }
                    });
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Launch;
    fn probe() -> EpicProbe {
        EpicProbe {
            uid: "game".into(),
            app: "ns:item:artifact".into(),
            version: "112".into(),
            dir: r"D:\Epic\Game".into(),
            manifest: r"D:\Epic\Game\.egstore\abc.manifest".into(),
            digest: [3; 32],
            bytes: 42,
        }
    }

    #[test]
    fn epic_alias_rejects_relogin_different_owner_and_changed_bytes() {
        let api = Arc::new(EpicGames::new());
        let check = Check {
            probe: probe(),
            owner: 21,
            login: Arc::downgrade(&api),
            result: Arc::new(OnceLock::from(true)),
            started: Instant::now(),
        };
        let mut trial = probe();
        trial.bytes = 0;
        assert!(check.valid(21, &api, &trial));
        assert!(!check.valid(22, &api, &trial));
        assert!(!check.valid(21, &Arc::new(EpicGames::new()), &trial));
        trial.digest[5] = 4;
        assert!(!check.valid(21, &api, &trial));
        trial = probe();
        trial.app = "alt:other:artifact".into();
        assert!(!check.valid(21, &api, &trial));
        trial = probe();
        trial.dir = r"C:\Other".into();
        assert!(!check.valid(21, &api, &trial));
    }

    #[test]
    fn epic_alias_fills_only_an_existing_exact_empty_slot() {
        let probe = probe();
        let mut games = library::catalog();
        games.truncate(1);
        games[0].uid = probe.uid.clone();
        games[0].sources.clear();
        assert!(!attach(&mut games, &probe));
        let launch = |name: &str| Launch {
            target: Target::Epic(name.into()),
            dir: Default::default(),
            bytes: 0,
        };
        games[0].owned = true;
        games[0].sources = vec![launch("other:item:artifact")];
        assert!(!attach(&mut games, &probe));
        games[0].sources.push(launch(&probe.app));
        games[0].owned = false;
        assert!(!attach(&mut games, &probe));
        games[0].owned = true;
        assert!(attach(&mut games, &probe));
        assert_eq!(games[0].sources.len(), 2);
        assert_eq!(games[0].sources[0].dir, probe.dir);
        assert_eq!(games[0].sources[0].bytes, 42);
        assert_eq!(games[0].drive, 'D');
        assert!(!attach(&mut games, &probe));
    }
}
