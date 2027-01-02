//! Keep games and the download queue alive when the main window is closed.
//! This is a window lifetime only. It never grants ownership of a Steam process.
use crate::Launcher;
use async_channel::{Receiver, Sender, WeakSender};
use futures_util::FutureExt;
use gpui::{App, Task, Window};
use std::convert::Infallible;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::IsIconic};

// One channel per overlapping group. No polling and no strong sender on
// the UI side: dropping the last task (including cancellation) wakes waiters.
#[derive(Default)]
struct Activity(Option<(WeakSender<Infallible>, Receiver<Infallible>)>);

impl Activity {
    fn begin(&mut self) -> Sender<Infallible> {
        if let Some(tx) = self.0.as_ref().and_then(|(tx, _)| tx.upgrade()) {
            return tx;
        }
        let (tx, rx) = async_channel::bounded(1);
        self.0 = Some((tx.downgrade(), rx));
        tx
    }

    fn pending(&self) -> Option<&Receiver<Infallible>> {
        self.0
            .as_ref()
            .map(|(_, rx)| rx)
            .filter(|rx| !rx.is_closed())
    }
}

// A tray exit can land between the EXE exiting and the next regular poll.
// Wake the existing watchers. No second process scan or shutdown owner.
type Reply = Sender<Infallible>;

pub(super) struct ExitPoll {
    // Only the watcher keeps a strong sender. The UI can request a probe
    // through its weak handle until this watcher leaves the game loop.
    _send: Sender<Reply>,
    requests: Receiver<Reply>,
    reply: Option<Reply>,
}

impl Drop for ExitPoll {
    fn drop(&mut self) {
        // WeakSender keeps the queue allocation alive even after closure.
        // Release pending replies now, including a request made while the
        // watcher was already sampling the last process.
        self.requests.close();
        while self.requests.try_recv().is_ok() {}
    }
}

impl ExitPoll {
    pub(super) async fn wait(&mut self, delay: impl std::future::Future<Output = ()>) {
        // Retain a pending reply while a launcher hands off to a game.
        // A restored tray window cancels its request. Ignore stale queued
        // requests and wake immediately for the next explicit Exit.
        let delay = delay.fuse();
        futures_util::pin_mut!(delay);
        loop {
            futures_util::select_biased! {
                request = self.requests.recv().fuse() => {
                    let Ok(reply) = request else { return };
                    if !reply.is_closed() {
                        self.reply = Some(reply);
                        return;
                    }
                }
                _ = delay => return,
            }
        }
    }

    pub(super) fn game_alive(&mut self) {
        self.reply = None;
    }
}

// Either the worker takes the guard before unpacking or final exit
// revokes it during download. Neither side waits on network or UI.
pub(super) struct SteamWrite(Mutex<Option<Sender<Infallible>>>);

impl SteamWrite {
    pub(super) fn claim(&self) -> Option<Sender<Infallible>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

#[derive(Default)]
pub(crate) struct BackgroundGames {
    steam_watchers: Vec<WeakSender<Reply>>,
    // Dropping this sender wakes an exit that sampled an older set of games.
    steam_changed: Option<Sender<Infallible>>,
    games: Activity,
    writes: Activity,
    steam_write: Weak<SteamWrite>,
    deferred: Option<Task<()>>,
    checking: bool,
    exiting: bool,
    external: Option<Sender<Infallible>>,
    external_gap: bool,
}

impl BackgroundGames {
    // Each committed handoff stays live through process and Cloud cleanup.
    pub(super) fn begin(&mut self) -> Sender<Infallible> {
        self.games.begin()
    }

    pub(super) fn watch_steam(&mut self) -> ExitPoll {
        self.steam_watchers.retain(|tx| tx.upgrade().is_some());
        let (send, requests) = async_channel::bounded(1);
        self.steam_watchers.push(send.downgrade());
        self.steam_changed = None;
        ExitPoll {
            _send: send,
            requests,
            reply: None,
        }
    }

    fn poll_steam(&self) -> Option<Receiver<Infallible>> {
        let (reply, responses) = async_channel::bounded(1);
        for watcher in self.steam_watchers.iter().filter_map(WeakSender::upgrade) {
            // Only one exit can be pending. Replace a queued request from a
            // cancelled exit, even if its task has not been dropped yet.
            let _ = watcher.force_send(reply.clone());
        }
        drop(reply);
        (!responses.is_closed()).then_some(responses)
    }

    // Explicit Exit ignores games but must still finish a file transaction.
    pub(crate) fn begin_write(&mut self) -> Sender<Infallible> {
        self.writes.begin()
    }

    // steam_bootstrapping serializes attempts. A failed download drops its
    // reservation with the worker, even if the GPUI callback no longer runs.
    pub(super) fn reserve_steam_write(&mut self) -> Arc<SteamWrite> {
        let lease = Arc::new(SteamWrite(Mutex::new(Some(self.begin_write()))));
        self.steam_write = Arc::downgrade(&lease);
        lease
    }

    fn writes_on_exit(&self) -> Option<Receiver<Infallible>> {
        if let Some(lease) = self.steam_write.upgrade() {
            drop(lease.claim());
        }
        self.writes.pending().cloned()
    }

    pub(crate) fn draining(&self) -> bool {
        self.exiting || (self.closing() && !self.active())
    }

    pub(crate) fn exiting(&self) -> bool {
        self.exiting
    }

    // Reuse the existing Steam/Epic process snapshot. Do not lose the
    // overlay on a single missing sample during a bootstrapper handoff.
    pub(super) fn observe_external(&mut self, running: bool) {
        if running {
            if self.external.is_none() {
                self.external = Some(self.begin());
            }
            self.external_gap = false;
        } else if self.external.is_some() {
            if self.external_gap {
                self.external = None;
            }
            self.external_gap = !self.external_gap;
        }
    }

    fn pending(&self) -> Option<&Receiver<Infallible>> {
        self.games.pending()
    }

    pub(crate) fn active(&self) -> bool {
        self.pending().is_some()
    }

    pub(crate) fn writes_pending(&self) -> bool {
        self.writes.pending().is_some()
    }

    pub(crate) fn closing(&self) -> bool {
        self.exiting || self.deferred.as_ref().is_some_and(|task| !task.is_ready())
    }

    pub(crate) fn cancel_close(&mut self) {
        // The game and file writers own their senders independently. Restoring
        // the window cancels only the waiter, including an Exit during a write.
        self.deferred = None;
        self.steam_changed = None;
        self.exiting = false;
    }
}

// Discover additional games less frequently while a tracked game
// already holds the launcher open. Never delay a known game's exit, restore
// or the independent final snapshot in external_check.
pub(super) fn scan_external_now(
    in_tray: bool,
    playing: bool,
    external_game: bool,
    since: Option<std::time::Duration>,
) -> bool {
    !in_tray || !playing || external_game || since.is_none_or(|t| t.as_secs() >= 8)
}

fn parked(handle: isize) -> bool {
    #[cfg(any(not(feature = "previews"), test))]
    if !cfg!(test) && crate::instance::parked(handle) {
        return true;
    }
    let _ = handle;
    false
}

pub(crate) fn in_background(handle: isize) -> bool {
    parked(handle) || (handle != 0 && unsafe { IsIconic(handle as HWND) != 0 })
}

// Check the small gap between a game opening in another launcher and the
// existing process tracker observing it. Never scan processes on the UI thread.
fn external_check(window: &Window, cx: &App) -> Option<Task<bool>> {
    if cfg!(any(test, feature = "previews")) {
        return None;
    }
    let entity = window.root::<Launcher>().flatten()?;
    let app = entity.read(cx);
    if app.needs_welcome() || app.rt.background_games.active() {
        return None;
    }
    let index = app.rt.activity_index.clone();
    Some(cx.background_executor().spawn(async move {
        crate::native::steam_activity().0 != 0 || (!index.is_empty() && !index.sample().is_empty())
    }))
}

// Both the custom caption button and Windows WM_CLOSE come through here.
pub(crate) fn should_close(window: &mut Window, cx: &mut App) -> bool {
    let Some(app) = window.root::<Launcher>().flatten() else {
        return true;
    };
    let rt = &app.read(cx).rt;
    #[cfg(any(not(feature = "previews"), test))]
    if crate::instance::take_tray_exit(rt.window_handle) {
        app.update(cx, |a, cx| a.end_voice_on_quit(cx));
        return close_after_writes(&app, window, cx, true);
    }
    if parked(rt.window_handle) {
        return false;
    }
    if rt.background_games.checking || rt.background_games.closing() {
        return false;
    }
    if let Some(check) = external_check(window, cx) {
        app.update(cx, |a, _| a.rt.background_games.checking = true);
        window
            .spawn(cx, async move |cx| {
                let running = check.await;
                let _ = cx.update(|window, cx| {
                    app.update(cx, |a, _| {
                        a.rt.background_games.checking = false;
                        if running {
                            a.rt.background_games.observe_external(true);
                        }
                    });
                    if !park_if_busy(&app, window, cx)
                        && close_after_writes(&app, window, cx, false)
                    {
                        window.remove_window();
                    }
                });
            })
            .detach();
        return false;
    }
    !park_if_busy(&app, window, cx) && close_after_writes(&app, window, cx, false)
}

// Called only at the final close boundary. The last write includes the UI
// callback persisting the download receipt or committing the verified save.
fn pending_writes(app: &gpui::Entity<Launcher>, cx: &mut App) -> Option<Receiver<Infallible>> {
    let pending = app.read(cx).rt.background_games.writes_on_exit()?;
    app.update(cx, |a, _| a.rt.installs.stop_for_exit());
    Some(pending)
}

enum BeforeExit {
    Writes(Receiver<Infallible>),
    Steam {
        replies: Receiver<Infallible>,
        changed: Receiver<Infallible>,
    },
}

fn before_exit(app: &gpui::Entity<Launcher>, cx: &mut App, poll: bool) -> Option<BeforeExit> {
    if let Some(pending) = pending_writes(app, cx) {
        return Some(BeforeExit::Writes(pending));
    }
    if poll {
        return app.update(cx, |a, _| {
            let jobs = &mut a.rt.background_games;
            let replies = jobs.poll_steam()?;
            let (send, changed) = async_channel::bounded(1);
            jobs.steam_changed = Some(send);
            Some(BeforeExit::Steam { replies, changed })
        });
    }
    None
}

fn close_after_writes(
    app: &gpui::Entity<Launcher>,
    window: &Window,
    cx: &mut App,
    explicit_exit: bool,
) -> bool {
    if app.read(cx).rt.background_games.exiting {
        return false;
    }
    let Some(mut pending) = before_exit(app, cx, explicit_exit) else {
        app.update(cx, |a, cx| a.end_voice_on_quit(cx));
        return true;
    };
    // Share one handoff budget across retries. A receipt must still finish,
    // and its write time must not consume the final process check.
    let mut remaining = super::steam_start::HANDOFF_GRACE + Duration::from_secs(3);
    let task = window.spawn(cx, async move |cx| loop {
        let poll = match pending {
            BeforeExit::Writes(writes) => {
                let _ = writes.recv().await;
                // The game can end while the final receipt is being written.
                explicit_exit && !remaining.is_zero()
            }
            BeforeExit::Steam { replies, changed } => {
                let start = cx.background_executor().now();
                // A launch already in flight can publish a new watcher while
                // another launcher is handing off. Ask the current set again.
                let retry = futures_util::select_biased! {
                    _ = changed.recv().fuse() => true,
                    _ = replies.recv().fuse() => false,
                    _ = cx.background_executor().timer(remaining).fuse() => false,
                };
                remaining = remaining.saturating_sub(cx.background_executor().now() - start);
                retry && !remaining.is_zero()
            }
        };
        let Ok(Some(next)) = cx.update(|window, cx| {
            let app = window.root::<Launcher>().flatten()?;
            if !app.read(cx).rt.background_games.exiting {
                return None;
            }
            // A game may have started while an installer was committing.
            // Only an explicit Exit from the tray may drop its overlay.
            if !explicit_exit && park_if_busy(&app, window, cx) {
                return None;
            }
            let next = before_exit(&app, cx, poll);
            if next.is_none() {
                app.update(cx, |a, cx| a.end_voice_on_quit(cx));
                window.remove_window();
            }
            next
        }) else {
            return;
        };
        pending = next;
    });
    app.update(cx, |a, _| {
        let jobs = &mut a.rt.background_games;
        jobs.deferred = Some(task);
        jobs.exiting = true;
    });
    false
}

fn background_work(app: &gpui::Entity<Launcher>, cx: &mut App) -> Option<Receiver<Infallible>> {
    app.read(cx)
        .rt
        .background_games
        .pending()
        .cloned()
        .or_else(|| app.update(cx, |a, _| a.rt.installs.wait_for_downloads()))
}

fn park_if_busy(app: &gpui::Entity<Launcher>, window: &mut Window, cx: &mut App) -> bool {
    #[cfg(any(not(feature = "previews"), test))]
    let handle = app.read(cx).rt.window_handle;
    let Some(pending) = background_work(app, cx) else {
        return false;
    };
    let task = after_games(window, cx, pending, |window, cx| {
        let app = window.root::<Launcher>().flatten()?;
        let rt = &app.read(cx).rt;
        let hidden = if cfg!(test) {
            !window.is_visible()
        } else {
            in_background(rt.window_handle)
        };
        if !rt.background_games.closing() || !hidden {
            return None;
        }
        // Recheck both before requesting final shutdown. The game and the
        // download queue can finish in either order, or restart on this turn.
        let next = background_work(&app, cx).or_else(|| pending_writes(&app, cx));
        if next.is_none() {
            app.update(cx, |a, cx| a.end_voice_on_quit(cx));
            window.remove_window();
        }
        next
    });
    app.update(cx, |app, _| {
        let jobs = &mut app.rt.background_games;
        jobs.deferred = Some(task);
        jobs.exiting = false;
    });
    #[cfg(any(not(feature = "previews"), test))]
    if !cfg!(test) && crate::instance::park(handle) {
        return true;
    }
    // A shell without a notification area must still leave a way back.
    // GPUI's test window delivers visibility changes explicitly.
    #[cfg(not(test))]
    window.minimize_window();
    true
}

// Hiding and minimizing are asynchronous. Observe before requesting it, even when a
// failed launch could finish before Windows processes the minimize request.
// Restoring without focus also cancels this particular request permanently.
fn after_games(
    window: &Window,
    cx: &App,
    mut pending: Receiver<Infallible>,
    mut finish: impl FnMut(&mut Window, &mut App) -> Option<Receiver<Infallible>> + 'static,
) -> Task<()> {
    let (hidden, visibility) = async_channel::bounded(1);
    if !window.is_visible() {
        let _ = hidden.try_send(());
    }
    let watch = window.observe_window_visibility(move |state, _, _| {
        if state.is_visible() {
            hidden.close();
        } else {
            let _ = hidden.try_send(());
        }
    });
    window.spawn(cx, async move |cx| {
        let _watch = watch;
        if visibility.recv().await.is_err() || visibility.is_closed() {
            return;
        }
        let hidden = cx.update(|window, cx| {
            if window.is_visible() {
                return false;
            }
            if let Some(app) = window.root::<Launcher>().flatten() {
                if !app.read(cx).rt.background_games.closing() {
                    return false;
                }
                app.update(cx, |app, cx| app.release_tray_resources(window, cx));
                // No OS frame is delivered to a hidden HWND. Replace the last
                // painted scene once so it stops pinning the retired images.
                // draw() updates GPUI's bookkeeping without presenting a frame.
                window.refresh();
                window.draw(cx).clear(cx);
            }
            true
        });
        if !matches!(hidden, Ok(true)) {
            return;
        }
        loop {
            futures_util::select_biased! {
                _ = visibility.recv().fuse() => break,
                _ = pending.recv().fuse() => {}
            }
            if let Ok(Some(check)) = cx.update(|window, cx| external_check(window, cx)) {
                if check.await {
                    let _ = cx.update(|window, cx| {
                        if let Some(app) = window.root::<Launcher>().flatten() {
                            app.update(cx, |a, _| a.rt.background_games.observe_external(true));
                        }
                    });
                }
            }
            let Ok(Some(next)) = cx.update(&mut finish) else {
                break;
            };
            pending = next;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_channel::TryRecvError;

    #[gpui::test]
    fn tray_download_reopen_preserves_the_worker_but_explicit_exit_stops_it(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::library::downloads::{Phase, Transfer};
        use crate::model::Target;
        use gpui::WindowVisibility;
        use std::{sync::atomic::Ordering, time::Instant};

        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let (win, stop, write, game) = ui.update(|w, cx| {
            let (stop, write, game) = app.update(cx, |a, _| {
                let target = Target::Steam(42);
                let mut row = Transfer::pending(target.clone(), "Game".into(), Some('D'));
                row.phase = Phase::Downloading;
                a.rt.installs.preview_running(row);
                let (_, attempt) = a.rt.installs.attempt(&target).unwrap();
                (
                    attempt.upgrade().unwrap(),
                    a.rt.background_games.begin_write(),
                    a.rt.background_games.begin(),
                )
            });
            assert!(!should_close(w, cx));
            (w.window_handle(), stop, write, game)
        });
        ui.simulate_visibility_change(WindowVisibility::Hidden);
        ui.run_until_parked();
        drop(game);
        ui.run_until_parked();
        ui.update(|_, cx| {
            assert!(!stop.load(Ordering::Acquire));
            app.update(cx, |a, cx| {
                assert!(a.rt.background_games.closing());
                assert!(!a.rt.background_games.active());
                a.rt.login.started(1, false);
                assert_eq!(
                    a.update_agreements(42, std::path::Path::new(""), 1, cx),
                    Some(crate::agreements::Gate::Review)
                );
            });
        });
        ui.simulate_visibility_change(WindowVisibility::Visible);
        ui.run_until_parked();
        ui.update(|w, cx| {
            assert!(!app.read(cx).rt.background_games.closing());
            assert!(!stop.load(Ordering::Acquire));
            assert!(!should_close(w, cx));
        });
        ui.simulate_visibility_change(WindowVisibility::Hidden);
        ui.run_until_parked();
        ui.update(|w, cx| {
            assert!(!stop.load(Ordering::Acquire));
            assert!(!close_after_writes(&app, w, cx, true));
            assert!(stop.load(Ordering::Acquire));
            assert!(app.read(cx).rt.background_games.exiting());
        });
        drop(write);
        cx.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
    }

    #[test]
    fn final_exit_revokes_downloads_but_preserves_claimed_steam_and_other_writes() {
        let mut jobs = BackgroundGames::default();
        let download = jobs.reserve_steam_write();
        assert!(jobs.writes_on_exit().is_none());
        assert!(download.claim().is_none());

        let game = jobs.begin();
        let download = jobs.reserve_steam_write();
        assert!(jobs.active());
        let publication = download.claim().unwrap();
        let wait = jobs.writes_on_exit().unwrap();
        assert!(!wait.is_closed());
        drop(publication);
        assert!(wait.is_closed());

        let write = jobs.begin_write();
        let next = jobs.reserve_steam_write();
        let wait = jobs.writes_on_exit().unwrap();
        assert!(next.claim().is_none());
        assert!(!wait.is_closed());
        drop(write);
        assert!(wait.is_closed());
        drop(game);
    }

    #[gpui::test]
    fn final_exit_does_not_reopen_setup_after_the_worker_completes(cx: &mut gpui::TestAppContext) {
        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        ui.update(|w, cx| {
            let guard = app.update(cx, |a, _| {
                a.rt.steam_bootstrapping = true;
                a.popup = crate::Popup::SteamSetup;
                a.rt.background_games.reserve_steam_write().claim().unwrap()
            });
            assert!(!close_after_writes(&app, w, cx, false));
            app.update(cx, |a, cx| {
                a.finish_steam_bootstrap(Ok(()), cx);
                assert!(a.popup == crate::Popup::None);
                assert!(!a.rt.steam_bootstrapping);
            });
            drop(guard);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn tray_exit_wakes_all_steam_watchers_before_dropping_the_window(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        let (win, mut live, mut ended) = ui.update(|w, cx| {
            let (live, ended) = app.update(cx, |a, _| {
                let jobs = &mut a.rt.background_games;
                (jobs.watch_steam(), jobs.watch_steam())
            });
            assert!(!close_after_writes(&app, w, cx, true));
            (w.window_handle(), live, ended)
        });
        ui.run_until_parked();
        let timer = std::future::pending::<()>;
        assert!(live.wait(timer()).now_or_never().is_some());
        assert!(ended.wait(timer()).now_or_never().is_some());
        live.game_alive();
        ui.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_ok());
        // A missing bootstrapper is not yet a confirmed game exit.
        assert!(ended.wait(timer()).now_or_never().is_none());
        let cleanup = crate::native::steam_client::begin_cleanup().unwrap();
        drop(ended);
        cx.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
        drop(cleanup);
        drop(live);
    }

    #[gpui::test]
    fn tray_exit_includes_a_launch_registered_during_another_handoff(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        let (win, mut first) = ui.update(|w, cx| {
            let first = app.update(cx, |a, _| a.rt.background_games.watch_steam());
            assert!(!close_after_writes(&app, w, cx, true));
            (w.window_handle(), first)
        });
        ui.run_until_parked();
        let timer = std::future::pending::<()>;
        assert!(first.wait(timer()).now_or_never().is_some());
        let mut last =
            ui.update(|_, cx| app.update(cx, |a, _| a.rt.background_games.watch_steam()));
        // Even when the original reply is ready too, the new game needs a probe.
        first.game_alive();
        ui.run_until_parked();
        assert!(first.wait(timer()).now_or_never().is_some());
        assert!(last.wait(timer()).now_or_never().is_some());
        first.game_alive();
        ui.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_ok());
        drop(last);
        cx.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
    }

    #[gpui::test]
    fn tray_exit_retries_share_one_budget_even_across_a_late_write(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        let (win, first) = ui.update(|w, cx| {
            let first = app.update(cx, |a, _| a.rt.background_games.watch_steam());
            assert!(!close_after_writes(&app, w, cx, true));
            (w.window_handle(), first)
        });
        ui.run_until_parked();
        ui.executor()
            .advance_clock(super::super::steam_start::HANDOFF_GRACE);
        let last = ui.update(|_, cx| app.update(cx, |a, _| a.rt.background_games.watch_steam()));
        ui.run_until_parked();
        assert_eq!(first.requests.len(), 1);
        assert_eq!(last.requests.len(), 1);
        let write = ui.update(|_, cx| app.update(cx, |a, _| a.rt.background_games.begin_write()));
        ui.executor().advance_clock(Duration::from_secs(4));
        ui.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_ok());
        drop(write);
        cx.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
    }

    #[gpui::test]
    fn tray_exit_probes_again_after_an_intervening_commit(cx: &mut gpui::TestAppContext) {
        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        let (win, mut watch) = ui.update(|w, cx| {
            let watch = app.update(cx, |a, _| a.rt.background_games.watch_steam());
            assert!(!close_after_writes(&app, w, cx, true));
            (w.window_handle(), watch)
        });
        let timer = std::future::pending::<()>;
        assert!(watch.wait(timer()).now_or_never().is_some());
        let write = ui.update(|_, cx| app.update(cx, |a, _| a.rt.background_games.begin_write()));
        watch.game_alive();
        ui.run_until_parked();
        assert!(watch.requests.is_empty());
        drop(write);
        ui.run_until_parked();
        assert!(watch.wait(timer()).now_or_never().is_some());
        drop(watch);
        cx.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
    }

    #[gpui::test]
    fn tray_exit_bounded_probe_never_cancels_an_active_write(cx: &mut gpui::TestAppContext) {
        use std::time::{Duration, Instant};
        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let (win, watch, write) = ui.update(|w, cx| {
            let (watch, write) = app.update(cx, |a, _| {
                let jobs = &mut a.rt.background_games;
                (jobs.watch_steam(), jobs.begin_write())
            });
            assert!(!close_after_writes(&app, w, cx, true));
            (w.window_handle(), watch, write)
        });
        ui.run_until_parked();
        ui.executor().advance_clock(Duration::from_secs(30));
        ui.run_until_parked();
        assert!(watch.requests.is_empty());
        ui.update(|_, cx| assert!(app.read(cx).rt.background_games.draining()));
        drop(write);
        ui.run_until_parked();
        assert_eq!(watch.requests.len(), 1);
        ui.update(|_, cx| assert!(app.read(cx).rt.background_games.draining()));
        ui.executor().advance_clock(Duration::from_secs(15));
        cx.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
        drop(watch);
    }

    #[test]
    fn tray_exit_dropped_watchers_and_cancelled_probes_cannot_hold_another_exit() {
        let mut jobs = BackgroundGames::default();
        let mut watch = jobs.watch_steam();
        let first = jobs.poll_steam().unwrap();
        let timer = std::future::pending::<()>;
        assert!(watch.wait(timer()).now_or_never().is_some());
        let next = {
            // Cancel and request another exit while the same wait future is
            // still suspended in the middle of a launcher handoff.
            let mut gap = std::pin::pin!(watch.wait(timer()));
            assert!(gap.as_mut().now_or_never().is_none());
            drop(first);
            drop(jobs.poll_steam().unwrap());
            let next = jobs.poll_steam().unwrap();
            assert!(gap.as_mut().now_or_never().is_some());
            next
        };
        assert!(!next.is_closed());
        watch.game_alive();
        assert!(next.is_closed());
        let queued = jobs.poll_steam().unwrap();
        drop(watch);
        assert!(queued.is_closed());
        assert!(jobs.poll_steam().is_none());
    }

    #[gpui::test]
    fn background_games_exit_waits_for_receipt_and_restore_but_never_for_the_game(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        let (win, game, transfer, restore) = ui.update(|w, cx| {
            let (game, transfer, restore) = app.update(cx, |a, _| {
                let jobs = &mut a.rt.background_games;
                (jobs.begin(), jobs.begin_write(), jobs.begin_write())
            });
            assert!(!close_after_writes(&app, w, cx, true));
            assert!(!close_after_writes(&app, w, cx, true));
            assert!(app.read(cx).rt.background_games.draining());
            (w.window_handle(), game, transfer, restore)
        });
        ui.run_until_parked();
        drop(transfer);
        ui.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_ok());
        drop(restore);
        cx.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
        drop(game);
    }

    #[gpui::test]
    fn background_games_restore_cancels_exit_during_write_and_allows_another_exit(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::WindowVisibility;
        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        ui.simulate_visibility_change(WindowVisibility::Hidden);
        let (win, game, write) = ui.update(|w, cx| {
            // The main window cancels a close on restore even without focus.
            w.observe_window_visibility(|state, window, cx| {
                if state.is_visible() {
                    let app = window.root::<Launcher>().flatten().unwrap();
                    app.update(cx, |a, _| a.rt.background_games.cancel_close());
                }
            })
            .detach();
            let (game, write) = app.update(cx, |a, _| {
                let jobs = &mut a.rt.background_games;
                (jobs.begin(), jobs.begin_write())
            });
            assert!(!close_after_writes(&app, w, cx, true));
            (w.window_handle(), game, write)
        });
        ui.run_until_parked();
        ui.simulate_visibility_change(WindowVisibility::Visible);
        ui.simulate_visibility_change(WindowVisibility::Hidden);
        drop(write);
        ui.run_until_parked();
        let next = ui.update(|w, cx| {
            let jobs = &app.read(cx).rt.background_games;
            assert!(jobs.active() && !jobs.closing() && !jobs.draining());
            let next = app.update(cx, |a, _| a.rt.background_games.begin_write());
            assert!(!close_after_writes(&app, w, cx, true));
            assert!(app.read(cx).rt.background_games.draining());
            next
        });
        ui.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_ok());
        drop(next);
        cx.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
        drop(game);
    }

    #[gpui::test]
    fn background_games_regular_close_parks_if_a_game_begins_during_commit(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        let (write, game) = ui.update(|w, cx| {
            let write = app.update(cx, |a, _| a.rt.background_games.begin_write());
            assert!(!should_close(w, cx));
            let game = app.update(cx, |a, _| a.rt.background_games.begin());
            (write, game)
        });
        drop(write);
        ui.run_until_parked();
        ui.update(|_, cx| {
            let jobs = &app.read(cx).rt.background_games;
            assert!(jobs.active() && jobs.closing() && !jobs.draining());
            app.update(cx, |a, _| a.rt.background_games.cancel_close());
        });
        drop(game);
    }

    #[gpui::test]
    fn background_games_regular_close_rechecks_writes_started_during_shutdown(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, ui) =
            cx.add_window_view(|_, cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        let (win, first) = ui.update(|w, cx| {
            let first = app.update(cx, |a, _| a.rt.background_games.begin_write());
            assert!(!should_close(w, cx));
            assert!(!should_close(w, cx));
            (w.window_handle(), first)
        });
        ui.run_until_parked();
        let second = ui.update(|_, cx| {
            drop(first);
            app.update(cx, |a, _| a.rt.background_games.begin_write())
        });
        ui.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_ok());
        drop(second);
        cx.run_until_parked();
        assert!(win.update(cx, |_, _, _| ()).is_err());
    }

    #[test]
    fn background_games_throttles_only_discovery_while_another_game_keeps_dash_alive() {
        use std::time::Duration;
        let elapsed = |s| Some(Duration::from_secs(s));
        assert!(scan_external_now(true, true, false, None));
        for s in [2, 4, 6] {
            assert!(!scan_external_now(true, true, false, elapsed(s)));
        }
        assert!(scan_external_now(true, true, false, elapsed(8)));
        assert!(scan_external_now(false, true, false, elapsed(2)));
        assert!(scan_external_now(true, false, false, elapsed(2)));
        assert!(scan_external_now(true, true, true, elapsed(2)));
    }

    #[test]
    fn background_games_external_handoff_keeps_overlay_through_a_single_gap() {
        let mut games = BackgroundGames::default();
        games.observe_external(true);
        let wait = games.pending().unwrap().clone();
        games.observe_external(false);
        games.observe_external(true);
        games.observe_external(false);
        assert!(games.active() && !wait.is_closed());
        let local = games.begin();
        games.observe_external(false);
        assert!(games.active());
        drop(local);
        assert!(!games.active() && wait.is_closed());
    }

    #[test]
    fn background_games_waits_for_the_last_watcher_in_either_order() {
        for reverse in [false, true] {
            let mut games = BackgroundGames::default();
            assert!(!games.active());
            let mut a = games.begin();
            let wait = games.pending().unwrap().clone();
            let mut b = games.begin();
            if reverse {
                std::mem::swap(&mut a, &mut b);
            }
            drop(a);
            assert!(games.active());
            assert_eq!(wait.try_recv(), Err(TryRecvError::Empty));
            drop(b);
            assert_eq!(wait.try_recv(), Err(TryRecvError::Closed));
            assert!(!games.active());
        }
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn background_games_hide_retires_the_last_scene_and_restores_the_banner(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::art::{Art, Kind::Hero};
        use gpui::WindowVisibility;
        use std::time::Instant;
        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = crate::runtime::Runtime::preview();
            app.motion = false;
            app
        });
        let (lease, key) = ui.update(|_, cx| {
            app.update(cx, |app, _| {
                let key = app.games[app.current()].library_art(Hero);
                (app.rt.background_games.begin(), (key, Hero))
            })
        });
        let draw = |ui: &mut gpui::VisualTestContext| {
            ui.update(|w, cx| w.draw(cx).clear(cx));
            ui.run_until_parked();
        };
        draw(ui);
        draw(ui);
        let (id, banner, bytes) = ui.update(|w, cx| {
            assert!(cx.has_asset::<Art>(&key));
            let image = w.get_asset::<Art>(&key, cx).unwrap().unwrap();
            assert!(w.has_image_atlas_entry(&image));
            assert!(!should_close(w, cx));
            // No eviction in the interval before the OS confirms the hide.
            assert!(cx.has_asset::<Art>(&key));
            (
                image.id,
                std::sync::Arc::downgrade(&image),
                image.as_bytes(0).unwrap().len(),
            )
        });
        ui.simulate_visibility_change(WindowVisibility::Hidden);
        ui.run_until_parked();
        ui.update(|w, cx| {
            assert!(app.read(cx).rt.background_games.closing());
            assert!(!cx.has_asset::<Art>(&key));
            assert!(!w.has_image_frame_atlas_entry(id, 0));
            assert!(
                banner.upgrade().is_none(),
                "hidden frame still holds the banner"
            );
            assert!(bytes > 0);
            eprintln!("tray fixture released {bytes} decoded banner bytes");
        });
        // Even a forced repaint cannot start a second load in the tray.
        draw(ui);
        ui.update(|_, cx| assert!(!cx.has_asset::<Art>(&key)));
        ui.simulate_visibility_change(WindowVisibility::Visible);
        ui.run_until_parked();
        draw(ui);
        draw(ui);
        ui.update(|w, cx| {
            assert!(!app.read(cx).rt.background_games.closing());
            let image = w.get_asset::<Art>(&key, cx).unwrap().unwrap();
            assert_ne!(id, image.id);
            assert_eq!(image.as_bytes(0).unwrap().len(), bytes);
            assert!(w.has_image_atlas_entry(&image));
        });
        drop(lease);
    }

    #[gpui::test]
    fn background_games_fast_exit_waits_for_minimize_and_rechecks_the_next_game(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::WindowVisibility;
        use std::{cell::Cell, rc::Rc};

        let window = cx.add_window(|_, _| gpui::Empty);
        let mut games = BackgroundGames::default();
        let first = games.begin();
        let pending = games.pending().unwrap().clone();
        drop(first);
        let second = games.begin();
        let mut next = games.pending().cloned();
        let calls = Rc::new(Cell::new(0));
        let count = calls.clone();
        let _task = window
            .update(cx, |_, w, cx| {
                after_games(w, cx, pending, move |_, _| {
                    count.set(count.get() + 1);
                    next.take()
                })
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(calls.get(), 0);
        cx.simulate_window_visibility_change(window.into(), WindowVisibility::Hidden);
        cx.run_until_parked();
        assert_eq!(calls.get(), 1);
        drop(second);
        cx.run_until_parked();
        assert_eq!(calls.get(), 2);
    }

    #[gpui::test]
    fn background_games_restore_then_minimize_is_not_a_second_close(cx: &mut gpui::TestAppContext) {
        use gpui::WindowVisibility;
        let window = cx.add_window(|_, _| gpui::Empty);
        cx.simulate_window_visibility_change(window.into(), WindowVisibility::Hidden);
        let mut games = BackgroundGames::default();
        let lease = games.begin();
        let pending = games.pending().unwrap().clone();
        games.deferred = Some(
            window
                .update(cx, |_, w, cx| {
                    after_games(w, cx, pending, |_, _| panic!("restored window closed"))
                })
                .unwrap(),
        );
        cx.run_until_parked();
        assert!(games.closing());
        cx.simulate_window_visibility_change(window.into(), WindowVisibility::Visible);
        cx.simulate_window_visibility_change(window.into(), WindowVisibility::Hidden);
        drop(lease);
        cx.run_until_parked();
        assert!(!games.closing());
    }

    #[gpui::test]
    fn background_games_reopening_does_not_cancel_game_tracking(cx: &mut gpui::TestAppContext) {
        let mut games = BackgroundGames::default();
        let lease = games.begin();
        let wait = games.pending().unwrap().clone();
        games.deferred = Some(cx.foreground_executor().spawn(async move {
            let _ = wait.recv().await;
        }));
        cx.run_until_parked();
        assert!(games.closing());
        games.cancel_close();
        assert!(!games.closing());
        assert!(games.active());
        drop(lease);
        assert!(!games.active());
        games.deferred = Some(Task::ready(()));
        assert!(!games.closing());
    }

    #[test]
    fn background_games_new_handoff_cannot_reopen_the_previous_waiter() {
        let mut games = BackgroundGames::default();
        let aborted = games.begin();
        let old = games.pending().unwrap().clone();
        drop(aborted);
        let next = games.begin();
        assert!(old.is_closed());
        assert!(games.active());
        games.cancel_close();
        assert!(games.active());
        drop(next);
        assert!(games.pending().is_none());
    }
}
