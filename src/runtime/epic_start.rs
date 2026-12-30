//! A single Play intent can cross one automatic renewal on the same worker.
//! Never reuse a prepared command (or its exchange code) across sessions.
use super::{Cx, Launcher, REPAIR_REQUIRED};
use crate::{
    install::{epic::PreparedGame, play::Settings},
    model::{Launch, Target},
    native,
};
use egs_api::EpicGames;
use gpui::{AsyncApp, WeakEntity};
use std::{
    path::PathBuf,
    process::Child,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

const CHANGED: &str = "Аккаунт, игра или параметры запуска изменились. Повторите запуск.";
const TIMEOUT: &str = "Время ожидания запуска Epic Games истекло. Повторите запуск.";
const UNCONFIRMED: &str = "Epic Games не подтвердил лицензию на игру";
type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Start {
    profile: u64,
    active: u64,
    slot: u64,
    owner: String,
    preferred: Option<u64>,
    uid: String,
    source: Launch,
    settings: Settings,
    original: Weak<EpicGames>,
    prepared_for: Option<Weak<EpicGames>>,
    awaiting_grant: bool,
    deadline: Instant,
}

enum Step<T> {
    Wait,
    Prepare(Arc<EpicGames>),
    Started(T),
}

impl Start {
    pub(super) fn capture(
        app: &Launcher,
        uid: &str,
        source: &Launch,
        owner: Option<u64>,
        settings: &Settings,
    ) -> Result<Self> {
        let awaiting_grant = app.epic_launch_access(&source.target, owner)?.is_none();
        let slot = owner.ok_or(CHANGED)?;
        let link = app
            .rt
            .all_epic()
            .find(|e| e.generation == slot)
            .ok_or(CHANGED)?;
        if !awaiting_grant && !link.grant_catalog_ready() {
            return Err(UNCONFIRMED);
        }
        Ok(Self {
            profile: app.rt.profile_key,
            active: app.rt.egs.generation,
            slot,
            owner: link.id.clone(),
            // A one-shot owner choice is normally cleared after capture.
            preferred: app.rt.update_owner(&source.target),
            uid: uid.to_owned(),
            source: source.clone(),
            settings: settings.clone(),
            original: Arc::downgrade(link.session.as_ref().ok_or(CHANGED)?),
            prepared_for: None,
            awaiting_grant,
            deadline: Instant::now() + Duration::from_secs(120),
        })
    }

    fn advance<T>(
        &mut self,
        app: &Launcher,
        commit: impl FnOnce() -> Result<T>,
    ) -> Result<Step<T>> {
        let rt = &app.rt;
        if Instant::now() >= self.deadline {
            return Err(TIMEOUT);
        }
        if rt.installs.contains(&self.source.target) {
            return Err("Дождитесь окончания установки игры");
        }
        if app.needs_repair(&self.source) {
            return Err(REPAIR_REQUIRED);
        }
        if rt.background_games.draining()
            || rt.egs.generation != self.active
            || rt.update_owner(&self.source.target) != self.preferred
            || rt
                .accounts
                .chosen
                .as_ref()
                .is_some_and(|(target, slot)| target == &self.source.target && *slot != self.slot)
            || !app.epic_launch_current(self.profile, &self.uid, &self.source)
            || rt.prefs.play_settings(&self.source.target) != self.settings
        {
            return Err(CHANGED);
        }
        let link = rt
            .all_epic()
            .find(|e| e.generation == self.slot && e.id == self.owner)
            .ok_or(CHANGED)?;
        let current = link.session.as_ref().ok_or("Сеанс Epic Games прерван")?;
        if Arc::as_ptr(current) != self.original.as_ptr() {
            if !link.renewed_from(&self.original) {
                return Err(CHANGED);
            }
            self.awaiting_grant = true;
        }
        // The worker has already been signalled. No SDK access or new
        // refresh request is necessary while that same slot is waiting.
        if self.awaiting_grant && link.can_wait_for_renewal() {
            self.prepared_for = None;
            return Ok(Step::Wait);
        }
        let Some(api) = app.epic_launch_access(&self.source.target, Some(self.slot))? else {
            self.awaiting_grant = true;
            self.prepared_for = None;
            return Ok(Step::Wait);
        };
        // A failed refresh keeps the display library, even when the SDK
        // session has not changed. Recheck the live grant before spawning.
        if !link.grant_catalog_ready() {
            return Err(UNCONFIRMED);
        }
        if self
            .prepared_for
            .as_ref()
            .is_some_and(|s| s.as_ptr() == Arc::as_ptr(&api))
        {
            return commit().map(Step::Started);
        }
        self.prepared_for = Some(Arc::downgrade(&api));
        Ok(Step::Prepare(api))
    }

    // Check the cancellation serial, revalidate and spawn in the same UI turn.
    fn poll<T>(
        &mut self,
        app: &mut Launcher,
        serial: u64,
        cx: &mut Cx,
        commit: impl FnOnce() -> Result<T>,
    ) -> Option<Step<T>> {
        if app.rt.pending.get(&self.uid) != Some(&serial) {
            return None;
        }
        let next = self.advance(app, commit);
        if matches!(next, Ok(Step::Wait | Step::Prepare(_))) {
            return next.ok();
        }
        app.rt.pending.remove(&self.uid);
        app.rt.starting.remove(&self.uid);
        cx.notify();
        match next {
            Ok(started) => Some(started),
            Err(message) => {
                app.rt.end_launch(&self.uid);
                if message != CHANGED && app.rt.profile_key == self.profile {
                    native::log(message);
                    app.notice(message);
                }
                None
            }
        }
    }

    pub(super) async fn run(
        mut self,
        weak: &WeakEntity<Launcher>,
        serial: u64,
        cx: &mut AsyncApp,
    ) -> Option<(Child, PathBuf)> {
        let mut prepared: Option<Result<PreparedGame>> = None;
        loop {
            let step = weak
                .update(cx, |app, cx| {
                    self.poll(app, serial, cx, || {
                        let mut cmd = prepared.take().ok_or(CHANGED)??;
                        let path = cmd.executable().to_owned();
                        let child = cmd.spawn().map_err(|error| {
                            if error.kind() == std::io::ErrorKind::TimedOut {
                                TIMEOUT
                            } else {
                                "Не удалось запустить игру. Проверьте системные требования"
                            }
                        })?;
                        Ok((child, path))
                    })
                })
                .ok()??;
            // Drop the previous image lock before preparing a replacement.
            drop(prepared.take());
            match step {
                Step::Started(process) => return Some(process),
                Step::Wait => {
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await
                }
                Step::Prepare(api) => {
                    let Launch {
                        target: Target::Epic(id),
                        dir,
                        ..
                    } = self.source.clone()
                    else {
                        unreachable!("capture validates the Epic target");
                    };
                    let settings = self.settings.clone();
                    prepared = Some(
                        cx.background_executor()
                            .spawn(async move {
                                crate::install::prepare_game(
                                    api,
                                    id,
                                    dir,
                                    settings.mode,
                                    settings.extra,
                                )
                            })
                            .await,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{accounts::epic::Epic, view::home::GameAccess, GameAction};
    use gpui::{AppContext, TestAppContext};

    const APP: &str = "sandbox:catalog:artifact";
    const SERIAL: u64 = 7;

    fn begin(app: &mut Launcher, expired: bool) -> (usize, Start, tokio::sync::mpsc::Receiver<()>) {
        let i = app.index("cyberpunk");
        app.demo = false;
        app.rt = Default::default();
        let (owner, rx) = Epic::test_play_owner(11, APP, expired);
        app.rt.egs = owner;
        app.rt.profile_key = app.rt.selected_profile_key();
        let source = Launch {
            target: Target::Epic(APP.into()),
            dir: r"D:\Games\Example".into(),
            bytes: 42,
        };
        let game = &mut app.games[i];
        game.owned = true;
        game.sources = vec![source.clone()];
        game.drive = 'D';
        let uid = game.uid.clone();
        if expired {
            assert_eq!(app.source_access(&source.target), GameAccess::Retry);
            assert_eq!(app.game_access(&app.games[i]), GameAccess::Ready);
        }
        let start = Start::capture(app, &uid, &source, Some(11), &Settings::default()).unwrap();
        app.rt.pending.insert(uid.clone(), SERIAL);
        app.rt.starting.insert(uid.clone());
        app.rt.playing.insert(uid);
        (i, start, rx)
    }

    fn poll(start: &mut Start, app: &mut Launcher, cx: &mut Cx) -> Option<Step<()>> {
        start.poll(app, SERIAL, cx, || panic!("unexpected handoff"))
    }

    #[gpui::test]
    fn expired_epic_play_waits_for_the_same_owners_live_catalog_and_commits_once(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let (i, mut start, mut rx) = begin(a, true);
            assert!(matches!(poll(&mut start, a, cx), Some(Step::Wait)));
            assert!(rx.try_recv().is_ok() && rx.is_empty());
            assert!(matches!(poll(&mut start, a, cx), Some(Step::Wait)));
            assert!(rx.is_empty());
            a.rt.egs.test_play_login(3600);
            assert_eq!(a.game_access(&a.games[i]), GameAccess::Ready);
            assert!(matches!(poll(&mut start, a, cx), Some(Step::Wait)));
            assert!(rx.is_empty());
            a.rt.egs.test_play_catalog(APP);
            assert!(matches!(poll(&mut start, a, cx), Some(Step::Prepare(_))));
            let done = start.poll(a, SERIAL, cx, || Ok(()));
            assert!(matches!(done, Some(Step::Started(()))));
            assert!(poll(&mut start, a, cx).is_none());
            assert!(a.rt.pending.is_empty() && a.rt.starting.is_empty());
            assert!(a.rt.playing.contains(&start.uid));
        });
    }

    #[gpui::test]
    fn near_expiry_epic_start_signals_renewal_once(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let (_, first, mut rx) = begin(a, false);
            a.rt.egs.test_play_login(60);
            a.rt.egs.test_play_catalog(APP);
            let mut start =
                Start::capture(a, &first.uid, &first.source, Some(11), &first.settings).unwrap();
            assert!(rx.try_recv().is_ok());
            for _ in 0..3 {
                assert!(matches!(poll(&mut start, a, cx), Some(Step::Wait)));
                assert!(rx.is_empty());
            }
            a.rt.egs.test_play_login(3600);
            a.rt.egs.test_play_catalog(APP);
            assert!(matches!(poll(&mut start, a, cx), Some(Step::Prepare(_))));
            assert!(matches!(
                start.poll(a, SERIAL, cx, || Ok(())),
                Some(Step::Started(()))
            ));
            assert!(poll(&mut start, a, cx).is_none());
        });
    }

    #[gpui::test]
    fn epic_start_rejects_lost_catalog_before_and_after_preparation(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let (_, mut start, _rx) = begin(a, false);
            assert!(matches!(poll(&mut start, a, cx), Some(Step::Prepare(_))));
            // A catalog timeout invalidates the grant but preserves the row.
            a.rt.egs.latest_catalog = None;
            assert!(a.rt.egs.library.is_some() && a.rt.egs.session.is_some());
            assert!(poll(&mut start, a, cx).is_none());
            assert!(a.rt.pending.is_empty() && a.rt.starting.is_empty() && a.rt.playing.is_empty());
            assert!(matches!(
                Start::capture(a, &start.uid, &start.source, Some(11), &start.settings),
                Err(UNCONFIRMED)
            ));
        });
    }

    #[gpui::test]
    fn epic_renewal_during_preparation_discards_the_old_command(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let (_, mut start, _rx) = begin(a, false);
            let Some(Step::Prepare(old)) = poll(&mut start, a, cx) else {
                panic!()
            };
            a.rt.egs.test_play_login(3600);
            a.rt.egs.test_play_catalog(APP);
            let Some(Step::Prepare(new)) = poll(&mut start, a, cx) else {
                panic!()
            };
            assert!(!Arc::ptr_eq(&old, &new));
            assert!(matches!(
                start.poll(a, SERIAL, cx, || Ok(())),
                Some(Step::Started(()))
            ));
            assert!(poll(&mut start, a, cx).is_none());
        });
    }

    #[gpui::test]
    fn cancelled_epic_renewal_never_claims_a_new_click(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let (i, mut start, _rx) = begin(a, true);
            a.game_action(i, GameAction::Cancel, cx);
            assert!(a.rt.pending.is_empty() && a.rt.starting.is_empty() && a.rt.playing.is_empty());
            a.rt.pending.insert(start.uid.clone(), SERIAL + 1);
            a.rt.starting.insert(start.uid.clone());
            a.rt.egs.test_play_login(3600);
            a.rt.egs.test_play_catalog(APP);
            assert!(poll(&mut start, a, cx).is_none());
            assert_eq!(a.rt.pending[&start.uid], SERIAL + 1);
            assert!(a.rt.starting.contains(&start.uid));
        });
    }

    #[gpui::test]
    fn epic_renewal_rejects_replaced_login_revocation_and_changed_intent(cx: &mut TestAppContext) {
        for case in 0..10 {
            let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            app.update(cx, |a, cx| {
                let (i, mut start, rx) = begin(a, true);
                a.rt.egs.test_play_login(3600);
                a.rt.egs
                    .test_play_catalog(if case == 0 { "other" } else { APP });
                match case {
                    0 => {}
                    1 => a.rt.egs.session = None,
                    2 => a.rt.egs.generation += 1,
                    3 => a.rt.profile_key += 1,
                    4 => a.games[i].sources[0].dir = "D:/Other".into(),
                    5 => {
                        a.rt.prefs.launch_settings.insert(
                            crate::install::key(&start.source.target),
                            Settings {
                                mode: Some("fr".into()),
                                extra: String::new(),
                            },
                        );
                    }
                    6 => a.rt.accounts.chosen = Some((start.source.target.clone(), 12)),
                    7 => start.deadline = Instant::now(),
                    8 => a.games[i].drive = '-',
                    _ => {
                        a.rt.egs.test_play_login(3600);
                        a.rt.egs.test_play_catalog(APP);
                    }
                }
                assert!(poll(&mut start, a, cx).is_none(), "case {case}");
                assert!(
                    a.rt.pending.is_empty() && a.rt.starting.is_empty() && a.rt.playing.is_empty()
                );
                drop(rx);
            });
        }
    }
}
