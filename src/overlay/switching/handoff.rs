//! A game can create its window long after its process starts, or replace a
//! short-lived splash. Never transfer focus from a different application.
use super::*;

enum Next {
    Stop,
    Wait,
    Scan(Vec<Candidate>),
}

enum Front {
    BetweenWindows,
    Launcher,
    Launched(Surface),
    UserSwitched,
}

struct Handoff {
    main: Surface,
    target: Candidate,
    focused: Option<Surface>,
    deadline: Option<Instant>,
    attempts: u8,
}

impl Handoff {
    fn current(&self, app: &Launcher) -> bool {
        let session = &self.target.session;
        let windows = &app.rt.overlay.switching;
        windows.main == Some(self.main)
            && windows
                .returning
                .as_ref()
                .is_some_and(|(profile, uid)| *profile == session.profile && uid == &session.uid)
            && app.rt.profile_key == session.profile
            && app.rt.playing.contains(&session.uid)
            && app
                .couch_splash_uid()
                .map_or(self.focused.is_some(), |uid| uid == session.uid)
            && (app.rt.couch.active || app.couch_page_open())
            && !app.rt.background_games.closing()
            && app.popup == D::None
            && app.agreement.is_none()
            && !app.rt.login.active()
            && !app.changing_profile()
            && !app.quick_open()
            && self.deadline.is_none_or(|until| Instant::now() < until)
    }

    fn hide(&self, app: &mut Launcher, cx: &mut Cx) {
        if app.end_couch_splash(&self.target.session.uid) {
            cx.notify();
        }
    }

    fn acquired(&mut self, app: &mut Launcher, game: Surface, cx: &mut Cx) {
        if self.focused.is_none() {
            self.deadline = Some(Instant::now() + Duration::from_secs(45));
            self.hide(app, cx);
        }
        self.focused = Some(game);
        self.attempts = 0;
    }

    fn front(&self) -> Front {
        let Some(front) = Surface::foreground() else {
            return Front::BetweenWindows;
        };
        if front == self.main {
            // Alt-Tab or Guide returned to DASH while the game still exists.
            // Only a *vanished* splash permits a new search.
            if self.main.visible() && !self.focused.is_some_and(Surface::valid) {
                return Front::Launcher;
            }
        } else if self.focused == Some(front) || self.target.owns_surface(front) {
            return Front::Launched(front);
        }
        Front::UserSwitched
    }

    fn next(&mut self, app: &mut Launcher, cx: &mut Cx, front: Front) -> Next {
        if !self.current(app) {
            return Next::Stop;
        }
        match front {
            Front::BetweenWindows => return Next::Wait,
            Front::Launched(game) => {
                self.acquired(app, game, cx);
                return Next::Wait;
            }
            Front::UserSwitched => return Next::Stop,
            Front::Launcher if self.attempts >= 3 => return Next::Stop,
            Front::Launcher => {}
        }
        if app.rt.starting.contains(&self.target.session.uid) {
            return Next::Wait;
        }
        self.deadline
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(120));
        let games = app.window_candidates();
        if games.contains(&self.target) {
            Next::Scan(games)
        } else {
            Next::Wait
        }
    }

    fn activate(&mut self, app: &mut Launcher, game: Surface, cx: &mut Cx) {
        if !self.current(app) || !matches!(self.front(), Front::Launcher) {
            return;
        }
        // The scan ran off-thread. The user, profile, HWND or installation
        // can have changed while we were querying process images.
        let games = app.window_candidates();
        if games.contains(&self.target) && game.launch_target(&self.target, &games) {
            self.attempts += 1;
            game.activate_from(self.main);
            if game.visible_foreground() {
                self.acquired(app, game, cx);
                app.observe_game(&self.target.session, game);
            }
        }
    }
}

impl Launcher {
    pub(crate) fn mark_couch_launch(&mut self, uid: &str, source: &Launch, cx: &mut Cx) {
        if !self.rt.couch.active && !self.resume_couch_page(cx) {
            return;
        }
        self.begin_couch_splash(uid);
        let windows = &mut self.rt.overlay.switching;
        windows.handoff = None;
        windows.returning = Some((self.rt.profile_key, uid.into()));
        let main = windows.main;
        let target = self
            .games
            .iter()
            .find(|g| g.uid == uid)
            .and_then(|g| self.window_candidate(g, source));
        let (Some(main), Some(target)) = (main, target) else {
            // Some packaged games expose no verifiable executable. Show the
            // launch animation briefly, but never guess a window by title.
            let uid = uid.to_owned();
            self.rt.overlay.switching.handoff = Some(cx.spawn(async move |owner, cx| {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let _ = owner.update(cx, |app, cx| {
                    if app.end_couch_splash(&uid) {
                        cx.notify();
                    }
                });
            }));
            return;
        };
        let mut handoff = Handoff {
            main,
            target,
            focused: None,
            deadline: None,
            attempts: 0,
        };
        self.rt.overlay.switching.handoff = Some(cx.spawn(async move |owner, cx| {
            let start = Instant::now();
            loop {
                let delay = if handoff.focused.is_some() || start.elapsed() > Duration::from_secs(8)
                {
                    800
                } else {
                    350
                };
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                let front = handoff.front();
                let Ok(next) = owner.update(cx, |app, cx| handoff.next(app, cx, front)) else {
                    return;
                };
                let games = match next {
                    Next::Stop => break,
                    Next::Wait => continue,
                    Next::Scan(games) => games,
                };
                let target = handoff.target.clone();
                let game = cx
                    .background_executor()
                    .spawn(async move { Surface::launch_window(&target, &games) })
                    .await;
                if let Some(game) = game {
                    let _ = owner.update(cx, |app, cx| handoff.activate(app, game, cx));
                }
            }
            let _ = owner.update(cx, |app, cx| handoff.hide(app, cx));
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::AppContext;

    #[gpui::test]
    fn couch_handoff_waits_for_game_then_follows_only_a_vanished_splash(
        cx: &mut gpui::TestAppContext,
    ) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, cx| {
            let uid = app.games[0].uid.clone();
            let source = Launch {
                target: Target::Epic("sample".into()),
                dir: r"D:\Games\Demo".into(),
                bytes: 42,
            };
            app.games[0].sources = vec![source.clone()];
            app.rt.loading = false;
            app.rt.prefs.disable_overlay = true;
            app.rt.couch.active = true;
            app.rt.playing.insert(uid.clone());
            app.rt.starting.insert(uid.clone());
            app.mark_couch_launch(&uid, &source, cx);
            app.rt.overlay.switching.main = Some(Surface::PREVIEW);
            let mut handoff = Handoff {
                main: Surface::PREVIEW,
                target: app.window_candidate(&app.games[0], &source).unwrap(),
                focused: None,
                deadline: None,
                attempts: 0,
            };
            assert!(matches!(handoff.next(app, cx, Front::Launcher), Next::Wait));
            app.rt.starting.remove(&uid);
            assert!(matches!(
                handoff.next(app, cx, Front::Launcher),
                Next::Scan(_)
            ));
            assert!(matches!(
                handoff.next(app, cx, Front::BetweenWindows),
                Next::Wait
            ));
            assert!(matches!(
                handoff.next(app, cx, Front::UserSwitched),
                Next::Stop
            ));
            app.end_couch_splash(&uid);
            assert!(matches!(handoff.next(app, cx, Front::Launcher), Next::Stop));
            app.begin_couch_splash(&uid);
            assert!(matches!(
                handoff.next(app, cx, Front::Launched(Surface::PREVIEW)),
                Next::Wait
            ));
            assert!(app.couch_splash_uid().is_none());
            assert!(matches!(
                handoff.next(app, cx, Front::Launcher),
                Next::Scan(_)
            ));
            assert!(matches!(
                handoff.next(app, cx, Front::UserSwitched),
                Next::Stop
            ));
            handoff.attempts = 3;
            assert!(matches!(handoff.next(app, cx, Front::Launcher), Next::Stop));
            handoff.attempts = 0;
            handoff.deadline = Some(Instant::now());
            assert!(!handoff.current(app));
            handoff.deadline = None;
            assert!(handoff.current(app));
            app.clear_couch_return();
            assert!(!handoff.current(app));
        });
    }
}
