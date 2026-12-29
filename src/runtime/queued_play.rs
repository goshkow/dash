//! A cached Steam tile can accept a click before the live catalog arrives.
//! Keep the intent cancellable, without recording playtime or starting a client.
use super::{Cx, Duration, Game, Instant, Launcher, PathBuf, Target, A, D, REPAIR_REQUIRED};
use crate::{install::play::Settings, view::home::GameAccess};
use std::sync::{Arc, Weak};

const TIMEOUT: Duration = Duration::from_secs(20);

struct Slot {
    generation: u64,
    id: Option<u64>,
    session: Option<Weak<String>>,
}

pub(crate) struct Request {
    profile: u64,
    accounts: Vec<Slot>,
    chosen: Option<(Target, u64)>,
    owner: Option<u64>,
    uid: String,
    target: Target,
    dir: PathBuf,
    settings: Settings,
}

impl Launcher {
    // Neither a store listing nor a local Steam installation identifies an owner.
    pub(crate) fn can_wait_for_steam(&self, game: &Game) -> bool {
        !self.demo
            && self.visible(game)
            && game.installed()
            && game
                .sources
                .first()
                .is_some_and(|s| matches!(s.target, Target::Steam(1..)) && s.dir.is_absolute())
            && self.rt.profile_key != 0
            && self.rt.profile_key == self.rt.selected_profile_key()
            && self.rt.all_steam().any(|a| a.id.is_some())
    }

    pub(crate) fn steam_play_request(&self, game: &Game) -> Request {
        let source = &game.sources[0];
        Request {
            profile: self.rt.profile_key,
            accounts: self
                .rt
                .all_steam()
                .map(|a| Slot {
                    generation: a.generation,
                    id: a.id,
                    session: a.session.as_ref().map(Arc::downgrade),
                })
                .collect(),
            chosen: self.rt.accounts.chosen.clone(),
            owner: self.rt.preferred_owner(&source.target),
            uid: game.uid.clone(),
            target: source.target.clone(),
            dir: source.dir.clone(),
            settings: self.rt.prefs.play_settings(&source.target),
        }
    }

    pub(crate) fn play_or_wait(&mut self, i: usize, cx: &mut Cx) {
        let Some(game) = self.games.get(i) else {
            return;
        };
        if self.rt.starting.contains(&game.uid) {
            return;
        }
        if !self.can_wait_for_steam(game) {
            self.execute(i, cx);
            return;
        }
        let request = self.steam_play_request(game);
        if request.current(self) != Some(i) {
            return;
        }
        let access = self.game_access(game);
        if access != GameAccess::Checking && !(access == GameAccess::Ready && self.rt.loading) {
            request.resume(self, i, access, cx);
            return;
        }
        self.rt.launch_serial = self.rt.launch_serial.wrapping_add(1);
        let serial = self.rt.launch_serial;
        self.rt.pending.insert(request.uid.clone(), serial);
        self.rt.steam_progress.insert(
            request.uid.clone(),
            (serial, super::steam_progress::Stage::License),
        );
        self.rt.starting.insert(request.uid.clone());
        let start = Instant::now();
        cx.spawn(async move |weak, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let waiting = weak.update(cx, |app, cx| request.poll(app, serial, start.elapsed(), cx));
            if !matches!(waiting, Ok(true)) {
                break;
            }
        })
        .detach();
    }
}

impl Request {
    // A rescan may change the library session and reorder rows. Require the
    // same physical copy and account slots, allowing saved logins to finish.
    fn current(&self, app: &Launcher) -> Option<usize> {
        let rt = &app.rt;
        if app.demo
            || app.agreement.is_some()
            || rt.login.active()
            || rt.couch.active
            || app.needs_welcome()
            || app.changing_profile()
            || rt.profile_key != self.profile
            || rt.selected_profile_key() != self.profile
            || rt.accounts.steam.len() + 1 != self.accounts.len()
            || rt.all_steam().zip(&self.accounts).any(|(a, slot)| {
                a.generation != slot.generation
                    || a.id != slot.id
                    || slot.session.as_ref().is_some_and(|session| {
                        a.session
                            .as_ref()
                            .is_none_or(|now| session.as_ptr() != Arc::as_ptr(now))
                    })
            })
            || rt.accounts.chosen != self.chosen
            || self.owner.is_some() && rt.preferred_owner(&self.target) != self.owner
            || rt.prefs.play_settings(&self.target) != self.settings
            || rt.playing.contains(&self.uid)
            || rt.installs.contains(&self.target)
        {
            return None;
        }
        let i = app.games.iter().position(|g| g.uid == self.uid)?;
        let game = &app.games[i];
        let source = game.sources.first()?;
        ((app.popup == D::None || app.popup == D::Context(i))
            && app.visible(game)
            && game.installed()
            && source.target == self.target
            && source.dir == self.dir
            && !app.game_in_use(game)
            && app.transfer_for(game).is_none())
        .then_some(i)
    }

    // Even the first click may arrive after a catalog refresh.
    pub(crate) fn action(&self, app: &Launcher) -> Option<A> {
        let i = self.current(app)?;
        if app.popup != D::None || app.rt.starting.contains(&self.uid) {
            return None;
        }
        match app.game_access(&app.games[i]) {
            GameAccess::Checking | GameAccess::Ready => Some(A::Run(i)),
            access @ (GameAccess::Owner | GameAccess::Source) => app.game_access_action(i, access),
            _ => None,
        }
    }

    // Both context-menu clicks and queued launches need the live grant.
    // Never reinterpret Play as repair, install, purchase or a library sync.
    fn resume(&self, app: &mut Launcher, i: usize, access: GameAccess, cx: &mut Cx) {
        match access {
            GameAccess::Ready => app.execute(i, cx),
            GameAccess::Owner | GameAccess::Source => {
                if let Some(action) = app.game_access_action(i, access) {
                    app.act(action, cx);
                }
            }
            GameAccess::Repair(_) => app.notice(REPAIR_REQUIRED),
            _ => app.request_library_access(&self.target, cx),
        }
    }

    fn poll(&self, app: &mut Launcher, serial: u64, elapsed: Duration, cx: &mut Cx) -> bool {
        if app.rt.pending.get(&self.uid) != Some(&serial) {
            return false;
        }
        let current = self
            .current(app)
            .map(|i| (i, app.game_access(&app.games[i])));
        // The first menu row is Cancel. Never replace it with Play under
        // the cursor or commit a launch while the user is deciding.
        let menu = matches!(app.popup, D::Context(i) if app.games.get(i).is_some_and(|g| g.uid == self.uid));
        if current
            .is_some_and(|(_, access)| menu || app.rt.loading || access == GameAccess::Checking)
            && elapsed < TIMEOUT
        {
            return true;
        }
        app.rt.pending.remove(&self.uid);
        app.rt.steam_progress.remove(&self.uid);
        app.rt.starting.remove(&self.uid);
        if menu {
            app.popup = D::None;
        }
        if let Some((i, access)) = current {
            if elapsed >= TIMEOUT {
                app.notice("Steam не ответил вовремя. Повторите запуск.");
            } else {
                self.resume(app, i, access, cx);
            }
        }
        cx.notify();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{library, GameAction, Launch, Store};
    use gpui::{AppContext, Entity, TestAppContext};

    fn fixture(cx: &mut TestAppContext) -> Entity<Launcher> {
        cx.new(|cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            a.demo = false;
            a.rt = Default::default();
            a.rt.steam.id = Some(76561198000000007);
            a.rt.steam.generation = 55;
            a.rt.steam.busy = true;
            a.rt.profile_key = a.rt.selected_profile_key();
            a.games = [42, 43]
                .map(|id| {
                    let mut g =
                        Game::new("custom", "Test", Store::Steam, (0, 0), 0, '-', "", None, 0);
                    g.uid = format!("steam:{id}");
                    g.steam = id;
                    library::attach(
                        &mut g,
                        Launch {
                            target: Target::Steam(id),
                            dir: format!("D:/Games/{id}").into(),
                            bytes: 42,
                        },
                    );
                    g
                })
                .into();
            a
        })
    }

    #[gpui::test]
    fn first_click_follows_the_copy_and_waits_for_the_normal_owner_dialog(cx: &mut TestAppContext) {
        fixture(cx).update(cx, |a, cx| {
            let mut other = crate::accounts::Steam::default();
            let _secondary = other.test_update_catalog(42, 1);
            other.generation += 1;
            other.id = Some(other.id.unwrap() + 1);
            other.licenses_changing = true;
            a.rt.accounts.steam.push(other);
            let request = a.steam_play_request(&a.games[0]);
            assert_eq!(a.game_access(&a.games[0]), GameAccess::Checking);
            assert_eq!(a.hero_status(&a.games[0]), "ПРОДОЛЖИТЬ ИГРУ");
            a.games.swap(0, 1);
            let click = request.action(a).unwrap();
            assert!(matches!(click, A::Run(1)));
            a.act(click, cx);
            let serial = a.rt.pending[&request.uid];
            assert!(a.rt.starting.contains(&request.uid));
            assert!(a.rt.playing.is_empty() && request.action(a).is_none());
            assert_eq!(a.hero_status(&a.games[1]), "ПРОВЕРЯЕМ ЛИЦЕНЗИЮ");
            assert!(request.poll(a, serial, Duration::ZERO, cx));

            let _primary = a.rt.steam.test_update_catalog(42, 1);
            a.rt.steam.busy = false;
            a.rt.accounts.steam[0].licenses_changing = false;
            a.rt.accounts.invalidate_owners();
            a.rt.loading = true;
            a.games.swap(0, 1);
            assert_eq!(a.game_access(&a.games[0]), GameAccess::Ready);
            assert!(request.poll(a, serial, Duration::ZERO, cx));
            a.rt.loading = false;
            a.popup = D::Context(0);
            assert!(request.poll(a, serial, Duration::ZERO, cx));
            assert!(a.popup == D::Context(0));
            a.popup = D::None;
            assert!(!request.poll(a, serial, Duration::ZERO, cx));
            assert!(a.popup == D::Owners(0));
            assert!(a.rt.pending.is_empty() && a.rt.starting.is_empty() && a.rt.playing.is_empty());
        });
    }

    #[gpui::test]
    fn cancel_and_timeout_never_replay_or_clear_a_new_click(cx: &mut TestAppContext) {
        fixture(cx).update(cx, |a, cx| {
            let request = a.steam_play_request(&a.games[0]);
            a.game_action(0, GameAction::Launch, cx);
            let first = a.rt.pending[&request.uid];
            a.act(A::Run(0), cx);
            assert_eq!(a.rt.pending[&request.uid], first);
            a.game_action(0, GameAction::Cancel, cx);
            assert!(a.rt.pending.is_empty() && a.rt.starting.is_empty());
            a.act(A::Run(0), cx);
            let next = a.rt.pending[&request.uid];
            assert_ne!(first, next);
            assert!(!request.poll(a, first, TIMEOUT, cx));
            assert_eq!(a.rt.pending[&request.uid], next);
            a.popup = D::Context(0);
            assert!(!request.poll(a, next, TIMEOUT, cx));
            assert!(a.popup == D::Notice && a.rt.status.contains("вовремя"));
            assert!(a.rt.pending.is_empty() && a.rt.starting.is_empty() && a.rt.playing.is_empty());
        });
    }

    #[gpui::test]
    fn ready_click_and_queue_reject_changed_identity_copy_or_activity(cx: &mut TestAppContext) {
        fixture(cx).update(cx, |a, cx| {
            let _rx = a.rt.steam.test_update_catalog(42, 1);
            a.rt.steam.busy = false;
            let request = a.steam_play_request(&a.games[0]);
            a.games.swap(0, 1);
            assert!(matches!(request.action(a), Some(A::Run(1))));
            a.games[1].drive = '-';
            assert!(!a.can_wait_for_steam(&a.games[1]) && request.action(a).is_none());
            a.games[1].drive = 'D';
            a.games[1].sources[0].dir = "D:/Other".into();
            assert!(request.action(a).is_none());
            a.games[1].sources[0].dir = request.dir.clone();
            a.rt.accounts.chosen = Some((request.target.clone(), 55));
            assert!(request.action(a).is_none());
            a.rt.accounts.chosen = None;
            a.rt.loading = true;
            a.act(request.action(a).unwrap(), cx);
            let serial = a.rt.pending[&request.uid];
            a.rt.steam_game = 42;
            assert!(!request.poll(a, serial, Duration::ZERO, cx));
            a.rt.steam_game = 0;
            assert!(request.action(a).is_some());
            a.rt.steam.session = Some(Arc::new("replacement".into()));
            assert!(request.action(a).is_none());
            assert!(a.rt.pending.is_empty() && a.rt.playing.is_empty());
        });
    }

    #[gpui::test]
    fn a_context_click_cannot_use_an_expired_catalog(cx: &mut TestAppContext) {
        fixture(cx).update(cx, |a, cx| {
            drop(a.rt.steam.test_update_catalog(42, 1));
            a.rt.steam.busy = false;
            assert_eq!(a.game_access(&a.games[0]), GameAccess::Retry);
            a.game_action(0, GameAction::Launch, cx);
            assert!(a.popup == D::Notice && a.rt.status.contains("не подтверждена"));
            assert!(a.rt.pending.is_empty() && a.rt.playing.is_empty());
        });
    }

    #[gpui::test]
    fn no_repair_install_or_purchase_when_a_catalog_arrives(cx: &mut TestAppContext) {
        for id in [42, 43] {
            fixture(cx).update(cx, |a, cx| {
                let request = a.steam_play_request(&a.games[0]);
                a.act(A::Run(0), cx);
                let serial = a.rt.pending[&request.uid];
                let _rx = a.rt.steam.test_update_catalog(id, 1);
                a.rt.steam.busy = false;
                a.rt.accounts.invalidate_owners();
                if id == 42 {
                    a.rt.repair
                        .insert((request.target.clone(), request.dir.clone()));
                }
                assert!(!request.poll(a, serial, Duration::ZERO, cx));
                assert!(a.popup == D::Notice);
                assert_eq!(a.rt.status == REPAIR_REQUIRED, id == 42);
                assert!(a.rt.accounts.pending_install.is_none() && a.rt.transfers.is_empty());
                assert!(
                    a.rt.playing.is_empty() && a.rt.pending.is_empty() && a.agreement.is_none()
                );
            });
        }
    }
}
