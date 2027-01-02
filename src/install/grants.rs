use super::{Operation, Ordering, Progress, Queue, Result, Target};
use std::collections::HashSet;
pub(super) const PENDING: &str = "Steam обновляет лицензии. Продолжите загрузку после проверки";

#[derive(Default)]
pub(super) struct Grants {
    pending: bool,
    required: Vec<u32>,
    // None until the active session publishes a newer inventory.
    refreshed: Option<Vec<u32>>,
}
impl Grants {
    fn covers_plan(&self) -> bool {
        self.refreshed
            .as_ref()
            .is_none_or(|ids| self.required.iter().all(|id| ids.contains(id)))
    }
}
impl Progress {
    pub(super) fn select_dlc(&self, depots: &[(u32, u32)]) -> Result<()> {
        self.check()?;
        let mut grants = self.grants.lock().unwrap_or_else(|e| e.into_inner());
        grants.required = depots.iter().map(|(id, _)| *id).collect();
        if !grants.covers_plan() {
            return Err("Steam не подтвердил права на выбранные дополнения");
        }
        Ok(())
    }
    pub(super) fn confirm_access(&self) -> Result<()> {
        self.check()?;
        let grants = self.grants.lock().unwrap_or_else(|e| e.into_inner());
        if grants.pending {
            return Err(PENDING);
        }
        if !grants.covers_plan() {
            return Err("Изменились права на дополнения Steam");
        }
        Ok(())
    }
}
impl Queue {
    // Called only on a successful asset response from the authenticated slot.
    // Missing titles or artwork for any SKU cannot change this decision.
    pub(crate) fn recheck_epic(&mut self, slot: u64, assets: &HashSet<String>) -> bool {
        let mut changed = false;
        for (index, job) in self.jobs.iter_mut().enumerate() {
            if job.owner != slot || job.cancel || job.operation != Operation::Install {
                continue;
            }
            let Target::Epic(key) = &job.row.target else {
                continue;
            };
            if assets.contains(key) {
                continue;
            }
            job.resume = false;
            job.clear_manual_resume();
            if self.running && index == 0 {
                changed |= !job.stop.swap(true, Ordering::AcqRel);
            } else if job.row.phase != super::Phase::Paused {
                job.remember_pause(true, None);
                job.row.phase = super::Phase::Paused;
                job.row.speed = 0;
                job.row.logical_speed = Some(0);
                changed = true;
            }
        }
        self.notify_if_idle();
        changed
    }

    pub(crate) fn licenses_changing(&self, slot: u64) {
        if let Some(p) = self
            .active_steam
            .as_ref()
            .filter(|_| self.jobs.first().is_some_and(|j| j.owner == slot))
        {
            p.grants.lock().unwrap_or_else(|e| e.into_inner()).pending = true;
        }
    }

    /// A reconnect alone is not a revocation. A fresh inventory, on the
    /// other hand, can interrupt the journal right up to file publication.
    pub(crate) fn recheck_steam(
        &mut self,
        slot: u64,
        owned: impl FnOnce(u32) -> Option<Vec<u32>>,
    ) -> bool {
        let Some(p) = self.active_steam.as_ref() else {
            return false;
        };
        let Some(job) = self.jobs.first_mut().filter(|j| {
            self.running && j.owner == slot && !j.cancel && j.operation == Operation::Install
        }) else {
            return false;
        };
        let Target::Steam(id) = job.row.target else {
            return false;
        };
        let mut grants = p.grants.lock().unwrap_or_else(|e| e.into_inner());
        grants.pending = false;
        if let Some(ids) = owned(id) {
            grants.refreshed = Some(ids);
            if grants.covers_plan() {
                return false;
            }
        }
        job.resume = false;
        job.clear_manual_resume();
        p.stop.store(true, Ordering::Release);
        true
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::install::{tests::progress, Job, Phase, Transfer};
    pub(in crate::install) fn queue() -> Queue {
        let p = progress();
        let mut row = Transfer::pending(Target::Steam(10), "Game".into(), Some('D'));
        row.phase = Phase::Staging;
        let job = Job {
            owner: 7,
            receipt: None,
            row,
            dir: Default::default(),
            stop: p.stop.clone(),
            cancel: false,
            operation: Operation::Install,
            resume: false,
            run_now: false,
            play_during_session: false,
            move_files: Default::default(),
            background: None,
        };
        Queue {
            running: true,
            active_steam: Some(p),
            jobs: vec![job],
            ..Default::default()
        }
    }
    #[test]
    fn tray_download_releases_the_waiter_when_the_last_epic_asset_is_revoked() {
        let mut q = queue();
        q.active_steam = None;
        q.running = false;
        q.jobs[0].row.target = Target::Epic("studio:base:game".into());
        q.jobs[0].row.phase = Phase::Queued;
        let idle = q.wait_for_downloads().unwrap();
        assert!(!q.recheck_epic(8, &HashSet::new()));
        assert!(!idle.is_closed());
        assert!(q.recheck_epic(7, &HashSet::new()));
        assert!(idle.is_closed());
        assert!(q.wait_for_downloads().is_none());
    }

    #[test]
    fn epic_revocation_requires_the_same_slot_and_exact_asset() {
        let mut q = queue();
        let p = q.active_steam.take().unwrap();
        q.jobs[0].row.target = Target::Epic("studio:base:game".into());
        q.jobs[0].resume = true;
        q.jobs[0].run_now = true;
        let empty = HashSet::new();
        let owned = HashSet::from(["studio:base:game".into()]);
        let other = HashSet::from(["studio:dlc:game".into(), "other:base:game".into()]);
        assert!(!q.recheck_epic(8, &empty));
        assert!(!q.recheck_epic(7, &owned));
        assert!(p.confirm_access().is_ok());
        assert!(q.jobs[0].resume && q.jobs[0].run_now);
        assert!(q.recheck_epic(7, &other));
        assert!(p.confirm_access().is_err());
        assert!(!q.jobs[0].resume && !q.jobs[0].run_now);
        assert!(!q.recheck_epic(7, &empty));
    }

    #[test]
    fn queued_epic_revocation_is_paused_without_affecting_steam() {
        let mut q = queue();
        let mut other = queue().jobs.remove(0);
        other.row.target = Target::Epic("studio:base:game".into());
        other.row.phase = Phase::Queued;
        q.jobs.push(other);
        let empty = HashSet::new();
        assert!(!q.recheck_epic(8, &empty));
        assert_eq!(q.jobs[1].row.phase, Phase::Queued);
        assert!(q.recheck_epic(7, &empty));
        assert!(q.active_steam.as_ref().unwrap().confirm_access().is_ok());
        assert_eq!(q.jobs[1].row.phase, Phase::Paused);
        assert!(!q.recheck_epic(7, &empty));
    }

    #[test]
    fn confirmed_revocation_prevents_commit_even_during_staging() {
        let mut q = queue();
        let p = q.active_steam.clone().unwrap();
        p.select_dlc(&[(20, 21)]).unwrap();
        q.jobs[0].run_now = true;
        q.jobs[0].play_during_session = true;
        q.licenses_changing(9);
        assert!(p.confirm_access().is_ok());
        q.licenses_changing(7);
        assert_eq!(p.confirm_access(), Err(PENDING));
        assert!(!q.recheck_steam(9, |_| None));
        assert!(!q.recheck_steam(7, |id| (id == 10).then_some(vec![20, 31])));
        assert!(p.confirm_access().is_ok());
        assert!(!q.recheck_steam(7, |_| Some(vec![20])));
        assert!(q.jobs[0].run_now && q.jobs[0].play_during_session);
        q.jobs[0].resume = true;
        assert!(q.recheck_steam(7, |_| Some(vec![])));
        assert!(p.confirm_access().is_err());
        assert!(!q.jobs[0].resume);
        assert!(!q.jobs[0].run_now && !q.jobs[0].play_during_session);
    }
    #[test]
    fn revoked_before_metadata_reply_is_also_enforced() {
        let mut q = queue();
        let p = q.active_steam.clone().unwrap();
        assert!(!q.recheck_steam(7, |_| Some(vec![20])));
        assert!(p.select_dlc(&[(30, 31)]).is_err());
        assert!(q.recheck_steam(7, |_| None));
        assert!(p.check().is_err());
    }
}
