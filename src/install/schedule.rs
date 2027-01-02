use super::{Job, Operation, Phase, Queue, Transfer};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;

// Minutes since local midnight. Re-evaluating the wall clock on each tracker
// tick handles sleep, timezone changes and daylight savings without a timer.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Schedule {
    pub enabled: bool,
    pub start: u16,
    pub end: u16,
}
impl Default for Schedule {
    fn default() -> Self {
        Self {
            enabled: false,
            start: 60,
            end: 7 * 60,
        }
    }
}
const DAY: u16 = 24 * 60;
impl Schedule {
    pub fn bounds(self) -> (u16, u16) {
        if self.start >= DAY || self.end >= DAY || self.start == self.end {
            let d = Self::default();
            (d.start, d.end)
        } else {
            (self.start, self.end)
        }
    }
    pub fn adjust(&mut self, end: bool, forward: bool) {
        (self.start, self.end) = self.bounds();
        let (value, other) = if end {
            (&mut self.end, self.start)
        } else {
            (&mut self.start, self.end)
        };
        let delta = if forward { 30 } else { DAY - 30 };
        *value = (*value + delta) % DAY;
        if *value == other {
            *value = (*value + delta) % DAY;
        }
    }
    fn permits(self, minute: u16) -> bool {
        let (start, end) = self.bounds();
        !self.enabled
            || if start < end {
                (start..end).contains(&minute)
            } else {
                minute >= start || minute < end
            }
    }
    pub(super) fn outside(self) -> bool {
        if !self.enabled {
            return false;
        }
        let now = jiff::Zoned::now();
        !self.permits(now.hour() as u16 * 60 + now.minute() as u16)
    }
    pub fn time(minute: u16) -> String {
        format!("{:02}:{:02}", minute / 60, minute % 60)
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Hold {
    pub playing: Option<u64>,
    pub outside: bool,
}
impl Hold {
    fn game_blocks(self, j: &Job) -> bool {
        self.playing.is_some() && !(j.play_during_session && j.operation == Operation::Install)
    }

    pub(super) fn blocks(self, j: &Job) -> bool {
        self.game_blocks(j) || (self.outside && !j.run_now && j.operation == Operation::Install)
    }
}
impl Queue {
    pub(super) fn set_hold(&mut self, hold: Hold) {
        if self.hold.outside && !hold.outside {
            for j in &mut self.jobs {
                j.run_now = false;
            }
        }
        if self.hold.playing.is_some() && self.hold.playing != hold.playing {
            for j in &mut self.jobs {
                j.play_during_session = false;
            }
        }
        self.hold = hold;
        // Never interrupt a publish or convert an intentional pause into a resume.
        if self.running && hold.blocks(&self.jobs[0]) && self.request_stop() == Some(true) {
            self.jobs[0].resume = true;
        }
    }
    #[cfg(test)]
    pub(super) fn next_job(&self) -> Option<usize> {
        self.next_job_if(|_| true)
    }

    pub(super) fn next_job_if(&self, eligible: impl Fn(&Job) -> bool) -> Option<usize> {
        if self.running {
            return None;
        }
        self.jobs.iter().position(|j| {
            !j.cancel && j.row.phase == Phase::Queued && !self.hold.blocks(j) && eligible(j)
        })
    }
    fn held_job(&self, t: &Transfer) -> Option<&Job> {
        if t.phase != Phase::Queued {
            return None;
        }
        self.jobs
            .iter()
            .find(|j| j.row.matches(&t.target) && self.hold.blocks(j))
    }
    fn awaiting_review(&self, t: &Transfer) -> bool {
        t.phase == Phase::Paused
            && self.jobs.iter().any(|j| {
                j.row.matches(&t.target)
                    && j.receipt
                        .as_ref()
                        .is_some_and(super::resume::Receipt::needs_review)
            })
    }
    pub(crate) fn is_removing(&self, t: &Transfer) -> bool {
        self.jobs.iter().any(|job| {
            matches!(job.operation, Operation::Remove { .. }) && job.row.matches(&t.target)
        })
    }

    pub(crate) fn is_moving(&self, t: &Transfer) -> bool {
        self.jobs.iter().any(|job| {
            matches!(job.operation, Operation::Move { .. }) && job.row.matches(&t.target)
        })
    }

    pub fn label(&self, t: &Transfer) -> &'static str {
        if t.applying_changes() {
            "Применение изменений"
        } else if let Some(label) = t.local_check_label() {
            label
        } else if t.phase == Phase::Waiting && t.requested.is_none() && !self.contains(&t.target) {
            "Подготовка"
        } else if self.awaiting_review(t) {
            "Условия Steam"
        } else if let Some(j) = self.held_job(t) {
            if self.hold.game_blocks(j) {
                "После игры"
            } else {
                "По расписанию"
            }
        } else if t.phase == Phase::Verifying && self.running {
            match self
                .jobs
                .first()
                .filter(|j| j.row.matches(&t.target))
                .map(|j| &j.operation)
            {
                Some(super::Operation::Move { .. }) => "Перенос файлов",
                Some(super::Operation::Remove { .. }) => "Удаление файлов",
                _ => t.phase.label(),
            }
        } else {
            t.phase.label()
        }
    }
    pub fn can_control(&self, t: &Transfer) -> bool {
        match t.phase {
            Phase::Paused | Phase::Queued => self
                .jobs
                .iter()
                .any(|j| !j.cancel && j.row.phase == t.phase && j.row.matches(&t.target)),
            Phase::Downloading | Phase::Verifying => {
                self.running
                    && !self.publishing()
                    && self.jobs.first().is_some_and(|job| {
                        job.operation == Operation::Install
                            && job.row.matches(&t.target)
                            && !job.stop.load(Ordering::Acquire)
                    })
            }
            _ => false,
        }
    }

    pub fn command(&self, t: &Transfer) -> (&'static str, &'static str) {
        if matches!(t.phase, Phase::Verifying | Phase::Downloading) && self.can_control(t) {
            ("Пауза", "pause")
        } else if self.awaiting_review(t) {
            ("Проверить", "info")
        } else if let Some(j) = self.held_job(t) {
            if self.hold.game_blocks(j) {
                if j.operation == Operation::Install {
                    ("Продолжить", "play")
                } else {
                    ("Настройки", "gear")
                }
            } else {
                ("Сейчас", "play")
            }
        } else if t.phase == Phase::Queued {
            ("В начало", "up")
        } else {
            t.phase.command()
        }
    }
    pub fn waiting_on_schedule(&self, t: &Transfer) -> bool {
        self.held_job(t).is_some_and(|j| !self.hold.game_blocks(j))
    }
    pub fn waiting_on_game(&self, t: &Transfer) -> bool {
        self.held_job(t).is_some_and(|j| self.hold.game_blocks(j))
    }
    pub(crate) fn game_settings_only(&self, t: &Transfer) -> bool {
        self.held_job(t)
            .is_some_and(|j| self.hold.game_blocks(j) && j.operation != Operation::Install)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{library::Prefs, model::Target};
    use std::{path::PathBuf, sync::Arc};
    fn job(id: u32, phase: Phase) -> Job {
        let mut row = Transfer::pending(Target::Steam(id), format!("Game {id}"), Some('D'));
        row.phase = phase;
        Job {
            owner: 7,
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
        }
    }
    #[gpui::test]
    fn tray_download_continues_the_mixed_queue_and_quits_after_the_last_write(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::Launcher;
        use crate::runtime::game_window::should_close;
        use gpui::WindowVisibility;
        use std::{sync::atomic::Ordering, time::Instant};

        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let (win, write) = ui.update(|w, cx| {
            let write = app.update(cx, |a, _| {
                a.rt.prefs.schedule.enabled = false;
                let mut epic = job(2, Phase::Queued);
                epic.row.target = Target::Epic("test:epic:game".into());
                a.rt.installs = Queue {
                    running: true,
                    jobs: vec![
                        job(1, Phase::Downloading),
                        job(9, Phase::Paused),
                        epic,
                        job(3, Phase::Queued),
                    ],
                    ..Default::default()
                };
                a.rt.background_games.begin_write()
            });
            assert!(!should_close(w, cx));
            assert!(!should_close(w, cx));
            (w.window_handle(), write)
        });
        ui.simulate_visibility_change(WindowVisibility::Hidden);
        ui.run_until_parked();
        ui.update(|_, cx| {
            app.update(cx, |a, cx| {
                assert!(a.rt.background_games.closing());
                assert!(!a.rt.background_games.active());
                let q = &mut a.rt.installs;
                assert!(!q.jobs[0].stop.load(Ordering::Acquire));
                // Finish our first job. The remaining jobs exercise the real
                // worker and its error path without valid installation paths.
                q.jobs.remove(0);
                q.running = false;
                a.publish_jobs(cx);
                a.run_queue(cx);
                assert!(a.rt.installs.running);
                assert!(matches!(a.rt.installs.jobs[0].row.target, Target::Epic(_)));
            });
        });
        ui.run_until_parked();
        ui.update(|_, cx| {
            let q = &app.read(cx).rt.installs;
            assert!(!q.running && !q.has_downloads());
            assert!(q.jobs.iter().all(|j| j.row.phase == Phase::Paused));
            assert_eq!(q.jobs[0].row.target, Target::Steam(9));
            assert!(matches!(q.jobs[1].row.target, Target::Epic(_)));
            assert_eq!(q.jobs[2].row.target, Target::Steam(3));
        });
        drop(write);
        cx.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
    }

    #[test]
    fn tray_download_only_waits_for_owned_and_resumable_jobs() {
        let mut q = Queue::default();
        let mut external = job(3, Phase::Downloading).row;
        external.requested = None;
        q.merge(&mut vec![external]);
        q.jobs.push(job(1, Phase::Paused));
        q.jobs.push(job(2, Phase::Queued));
        q.jobs[1].cancel = true;
        assert!(q.wait_for_downloads().is_none());
        q.jobs[1].cancel = false;
        let idle = q.wait_for_downloads().unwrap();
        q.set_hold(Hold {
            playing: Some(1),
            outside: false,
        });
        q.notify_if_idle();
        assert!(!idle.is_closed());
        q.set_hold(Hold::default());
        assert_eq!(q.next_job(), Some(1));
        q.jobs[1].row.phase = Phase::Paused;
        q.notify_if_idle();
        assert!(idle.is_closed());
    }

    impl Queue {
        pub(crate) fn test_queued_storage(&mut self, remove: bool) -> Transfer {
            let mut j = job(42, Phase::Queued);
            j.operation = if remove {
                Operation::Remove { verify: false, profile: 7, record: [1; 32] }
            } else {
                Operation::Move { root: PathBuf::from(r"E:\Games\Test"), record: [0; 32] }
            };
            let row = j.row.clone();
            self.jobs = vec![j];
            self.running = false;
            row
        }

        pub(crate) fn test_removal(&mut self) -> Transfer {
            let mut j = job(42, Phase::Verifying);
            j.operation = Operation::Remove {
                verify: false,
                profile: 7,
                record: [1; 32],
            };
            let row = j.row.clone();
            self.jobs = vec![j];
            self.running = true;
            row
        }
    }

    #[test]
    fn install_can_be_paused_during_lookup_and_verification_but_not_publication() {
        let mut q = Queue {
            running: true,
            jobs: vec![job(1, Phase::Verifying)],
            ..Default::default()
        };
        let mut row = q.jobs[0].row.clone();
        assert_eq!(q.command(&row).0, "Пауза");
        row.total = 30_000;
        assert!(q.can_control(&row));
        q.jobs[0].operation = Operation::Remove {
            verify: false,
            profile: 7,
            record: [1; 32],
        };
        assert_eq!(q.label(&row), "Удаление файлов");
        assert!(!q.can_control(&row));
        q.jobs[0].operation = Operation::Install;
        q.jobs[0].row.phase = Phase::Staging;
        assert!(!q.can_control(&row));
        row.phase = Phase::Staging;
        assert!(!q.can_control(&row));
    }
    #[test]
    fn profile_change_cancels_only_removals_for_the_previous_profile() {
        let mut q = Queue {
            running: true,
            jobs: vec![
                job(1, Phase::Verifying),
                job(2, Phase::Queued),
                job(3, Phase::Queued),
                job(4, Phase::Queued),
            ],
            ..Default::default()
        };
        for (i, profile) in [7, 7, 9].into_iter().enumerate() {
            q.jobs[i].operation = Operation::Remove {
                verify: false,
                profile,
                record: [1; 32],
            };
        }
        q.stop_other_profile_removals(9);
        assert_eq!(q.jobs.len(), 3);
        assert!(q.jobs[0].cancel);
        assert!(q.jobs[0].stop.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(q.jobs[1].row.target, Target::Steam(3));
        assert_eq!(q.jobs[2].row.target, Target::Steam(4));
        assert!(q.jobs[1..].iter().all(|job| !job.cancel));
    }

    #[test]
    fn exit_checkpoint_and_publication_have_a_single_winner() {
        use super::super::{tests::progress, STOP};
        use std::sync::Barrier;

        for order in 0..3 {
            let meter = progress();
            let mut active = job(1, Phase::Verifying);
            active.stop = meter.stop.clone();
            let mut queue = Queue {
                running: true,
                jobs: vec![active],
                active_progress: Some(meter.clone()),
                ..Default::default()
            };
            let ready = Barrier::new(2);
            let result = std::thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    if order == 0 {
                        let outcome = meter.begin_publication();
                        ready.wait();
                        outcome
                    } else {
                        ready.wait();
                        meter.begin_publication()
                    }
                });
                if order == 1 {
                    queue.stop_for_exit();
                }
                ready.wait();
                queue.stop_for_exit();
                worker.join().unwrap()
            });
            let stopped = meter.stop.load(Ordering::Acquire);
            let publishing = meter.staging.load(Ordering::Acquire);
            assert_ne!(stopped, publishing);
            assert_eq!(result, if stopped { Err(STOP) } else { Ok(()) });
            if order != 2 {
                assert_eq!(stopped, order == 1);
            }
        }
    }

    #[gpui::test]
    fn publication_blocks_stale_pause_cancel_and_preemption(cx: &mut gpui::TestAppContext) {
        use super::super::{tests::progress, Launcher};
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        for target in [
            Target::Steam(1),
            Target::Epic("studio:base:artifact".into()),
        ] {
            app.update(cx, |a, cx| {
                let meter = progress();
                let mut active = job(1, Phase::Verifying);
                active.row.target = target.clone();
                active.stop = meter.stop.clone();
                let row = active.row.clone();
                a.rt.installs = Queue {
                    running: true,
                    jobs: vec![active, job(2, Phase::Queued)],
                    active_progress: Some(meter.clone()),
                    ..Default::default()
                };
                assert!(a.rt.installs.can_control(&row));
                meter.staging.store(true, Ordering::Release);
                assert!(!a.rt.installs.can_control(&row));
                a.rt.installs.stop_for_exit();
                a.manage_install(&target, false, cx);
                a.manage_install(&target, true, cx);
                a.manage_install(&Target::Steam(2), false, cx);
                a.rt.installs.set_hold(Hold {
                    outside: true,
                    playing: None,
                });
                let active = &a.rt.installs.jobs[0];
                assert!(!active.cancel && !active.resume);
                assert!(!meter.stop.load(Ordering::Acquire));
                assert_eq!(a.rt.installs.jobs[1].row.target, Target::Steam(2));
            });
        }
    }

    #[test]
    fn schedule_is_opt_in_and_observes_local_overnight_boundaries() {
        let prefs: Prefs = serde_json::from_str(r#"{"download_mbps":10}"#).unwrap();
        assert_eq!(prefs.download_mbps, 10);
        let mut s = prefs.schedule;
        assert!(s.permits(10 * 60));
        s.enabled = true;
        assert!(!s.permits(59) && s.permits(60) && s.permits(419) && !s.permits(420));
        s.start = 23 * 60 + 30;
        assert!(s.permits(0) && s.permits(1439) && s.permits(1420));
        assert!(s.permits(23 * 60 + 30) && !s.permits(23 * 60 + 29));
        s.adjust(false, true);
        assert_eq!(s.start, 0);
        s.adjust(false, false);
        assert_eq!(s.start, 1410);
        s.end = 0;
        s.adjust(true, false);
        assert_eq!(s.end, 1380);
        s.start = u16::MAX;
        assert_eq!(s.bounds(), (60, 420));
    }
    #[test]
    fn schedule_defers_installs_only_and_manual_pause_survives() {
        let mut q = Queue {
            jobs: vec![
                job(1, Phase::Paused),
                job(2, Phase::Queued),
                job(3, Phase::Queued),
            ],
            ..Default::default()
        };
        q.jobs[2].operation = Operation::Move { root: "F:\\Games".into(), record: [0; 32] };
        q.set_hold(Hold {
            outside: true,
            playing: None,
        });
        assert_eq!(q.next_job(), Some(2));
        assert!(q.waiting_on_schedule(&q.jobs[1].row));
        assert!(!q.waiting_on_schedule(&q.jobs[0].row));
        q.jobs[1].run_now = true;
        assert_eq!(q.next_job(), Some(1));
        q.set_hold(Hold {
            outside: true,
            playing: Some(1),
        });
        assert_eq!(q.next_job(), None);
        assert!(q.waiting_on_game(&q.jobs[1].row));
        q.set_hold(Hold::default());
        assert_eq!(q.next_job(), Some(1));
        assert!(!q.jobs[1].run_now);
        q.set_hold(Hold {
            outside: true,
            playing: None,
        });
        assert_eq!(q.next_job(), Some(2));
    }
    #[gpui::test]
    fn resume_click_during_another_game_respects_both_settings(cx: &mut gpui::TestAppContext) {
        use super::super::Launcher;
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        for (pause, phase) in [
            (false, Phase::Paused),
            (true, Phase::Paused),
            (true, Phase::Queued),
        ] {
            app.update(cx, |a, cx| {
                a.rt.steam_game = 1422450;
                a.rt.prefs.pause_while_playing = pause;
                a.rt.prefs.schedule.enabled = false;
                let hold = a.hold();
                assert_eq!(hold.playing.is_some(), pause);
                let task = job(2694490, phase);
                let row = task.row.clone();
                // A synthetic publication keeps the real worker idle while
                // exercising the same transfer command as the UI.
                a.rt.installs = Queue {
                    running: true,
                    hold,
                    jobs: vec![job(3, Phase::Staging), task],
                    ..Default::default()
                };
                a.rt.transfers = vec![row.clone()];
                assert_eq!(a.rt.transfer_command(&row), ("Продолжить", "play"));
                a.control_transfer(0, cx);
                let q = &mut a.rt.installs;
                q.jobs.remove(0);
                q.running = false;
                q.set_hold(hold);
                assert_eq!(q.next_job(), Some(0));
                q.running = true;
                q.jobs[0].row.phase = Phase::Downloading;
                q.set_hold(hold);
                assert!(!q.jobs[0].stop.load(Ordering::Acquire));
                assert_eq!(a.rt.prefs.pause_while_playing, pause);
                // There may be no intervening zero AppID between observations.
                a.rt.steam_game = 77;
                a.update_auto_pause(cx);
                let active = &a.rt.installs.jobs[0];
                assert_eq!(active.stop.load(Ordering::Acquire), pause);
                assert!(!active.play_during_session);
            });
        }
    }

    #[test]
    fn explicit_resume_survives_ticks_and_only_overrides_the_current_game_pause() {
        let hold = Hold {
            playing: Some(1),
            outside: false,
        };
        let mut q = Queue {
            running: true,
            jobs: vec![job(1, Phase::Downloading), job(2, Phase::Queued)],
            ..Default::default()
        };
        q.set_hold(hold);
        assert!(q.jobs[0].resume);
        assert!(q.jobs[0].stop.load(Ordering::Acquire));
        // The worker has acknowledged the automatic pause.
        q.running = false;
        q.jobs[0].row.phase = Phase::Queued;
        q.jobs[0].resume = false;
        q.jobs[0].stop = Arc::default();
        let row = q.jobs[0].row.clone();
        assert!(q.waiting_on_game(&row));
        assert!(q.can_control(&row));
        assert!(!q.game_settings_only(&row));
        assert_eq!(q.command(&row), ("Продолжить", "play"));
        assert_eq!(q.next_job(), None);
        q.jobs[0].allow_manual_resume(hold);
        q.set_hold(hold);
        assert_eq!(q.next_job(), Some(0));
        assert!(q.waiting_on_game(&q.jobs[1].row));
        q.running = true;
        q.jobs[0].row.phase = Phase::Downloading;
        q.set_hold(hold);
        q.set_hold(hold);
        assert!(!q.jobs[0].stop.load(Ordering::Acquire));
        assert_eq!(q.command(&q.jobs[0].row), ("Пауза", "pause"));
        q.set_hold(Hold::default());
        assert!(!q.jobs[0].play_during_session);
        q.set_hold(hold);
        assert!(q.jobs[0].stop.load(Ordering::Acquire));
    }

    #[test]
    fn manual_pause_schedule_and_storage_keep_independent_guards() {
        let game = Hold {
            playing: Some(1),
            outside: false,
        };
        let mut q = Queue {
            jobs: vec![job(1, Phase::Paused), job(2, Phase::Queued)],
            ..Default::default()
        };
        q.jobs[1].operation = Operation::Move { root: "E:\\Games".into(), record: [0; 32] };
        q.set_hold(game);
        assert_eq!(q.command(&q.jobs[0].row), ("Продолжить", "play"));
        q.jobs[0].allow_manual_resume(game);
        q.jobs[0].row.phase = Phase::Queued;
        q.jobs[1].allow_manual_resume(game);
        assert!(q.game_settings_only(&q.jobs[1].row));
        assert_eq!(q.next_job(), Some(0));
        let both = Hold {
            outside: true,
            ..game
        };
        q.set_hold(both);
        assert_eq!(q.next_job(), None);
        assert!(q.waiting_on_schedule(&q.jobs[0].row));
        assert_eq!(q.command(&q.jobs[0].row), ("Сейчас", "play"));
        q.jobs[0].allow_manual_resume(both);
        assert_eq!(q.next_job(), Some(0));
        q.jobs[0].clear_manual_resume();
        q.jobs[0].row.phase = Phase::Paused;
        q.set_hold(Hold::default());
        assert_eq!(q.next_job(), Some(1));
        assert!(!q.jobs[0].run_now && !q.jobs[0].play_during_session);
        q.jobs[0].allow_manual_resume(Hold::default());
        q.jobs[0].row.phase = Phase::Queued;
        assert_eq!(q.next_job(), Some(0));
        q.set_hold(game);
        assert_eq!(q.next_job(), None);
    }

    #[gpui::test]
    fn promotion_preserves_queue_order_and_does_not_interrupt_storage(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::{tests::progress, Launcher, STOP};
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            a.rt.installs = Queue {
                running: true,
                jobs: vec![
                    job(1, Phase::Downloading),
                    job(2, Phase::Queued),
                    job(3, Phase::Queued),
                ],
                ..Default::default()
            };
            a.manage_install(&Target::Steam(3), false, cx);
            let q = &mut a.rt.installs;
            let active = q.jobs.remove(0);
            assert!(active.stop.load(Ordering::Acquire) && active.resume);
            q.running = false;
            q.interrupted(active, &progress(), STOP, &mut a.rt.transfer_msg);
            for (i, id) in [3, 1, 2].into_iter().enumerate() {
                assert_eq!(q.jobs[i].row.target, Target::Steam(id));
                assert_eq!(q.jobs[i].row.phase, Phase::Queued);
            }
            q.jobs[0].operation = Operation::Move { root: r"E:\Games".into(), record: [0; 32] };
            q.jobs[0].row.phase = Phase::Verifying;
            q.running = true;
            a.manage_install(&Target::Steam(2), false, cx);
            let q = &a.rt.installs;
            assert!(!q.jobs[0].stop.load(Ordering::Acquire));
            assert_eq!(q.jobs[1].row.target, Target::Steam(2));
        });
    }

    #[test]
    fn failed_preflight_cannot_auto_retry_or_keep_a_stale_check_cursor() {
        use super::super::{tests::progress, LocalCheck, BUSY};
        let mut active = job(1, Phase::Verifying);
        active.resume = true;
        active.row.staged = Some((90, 100));
        active.row.local_check = Some(LocalCheck::Reuse);
        let mut q = Queue::default();
        let mut notice = String::new();
        q.interrupted(active, &progress(), BUSY, &mut notice);
        assert_eq!(q.jobs[0].row.phase, Phase::Paused);
        assert_eq!(q.next_job(), None);
        assert_eq!(q.jobs[0].row.local_check, None);
        assert_eq!(q.jobs[0].row.staged, None);
        q.clear_failure(&Target::Steam(2), &mut notice);
        assert!(notice.contains(BUSY));
        q.clear_failure(&Target::Steam(1), &mut notice);
        assert!(notice.is_empty());
        let active = q.jobs.remove(0);
        q.interrupted(active, &progress(), BUSY, &mut notice);
        notice = "Новое уведомление".into();
        q.clear_failure(&Target::Steam(1), &mut notice);
        assert_eq!(notice, "Новое уведомление");
    }

    #[test]
    fn closing_window_only_resumes_jobs_it_stopped() {
        let hold = Hold {
            outside: true,
            playing: None,
        };
        for (phase, manual, should_resume) in [
            (Phase::Staging, false, false),
            (Phase::Downloading, true, false),
            (Phase::Verifying, false, true),
            (Phase::Downloading, false, true),
        ] {
            let mut q = Queue {
                running: true,
                jobs: vec![job(1, phase)],
                ..Default::default()
            };
            q.jobs[0].stop.store(manual, Ordering::Release);
            q.set_hold(hold);
            assert_eq!(q.jobs[0].resume, should_resume);
            assert_eq!(
                q.jobs[0].stop.load(Ordering::Acquire),
                manual || should_resume
            );
        }
    }
}
