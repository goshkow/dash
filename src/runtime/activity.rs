//! One process snapshot for the library, tray and overlay. A path match
//! conveys no account, playtime, screenshot ownership or licence information.
use super::*;
use crate::native::activity_index::{Active, Index, Source};
use std::sync::Arc;

const POLL: Duration = Duration::from_secs(2);

struct Observation {
    index: Arc<Index>,
    watched: Active,
    started: Instant,
}

impl Runtime {
    // Epic prepares its command asynchronously. Until spawn succeeds an
    // observed process is a separate launch which must block the command.
    fn preparing_epic(&self, source: &Source) -> bool {
        matches!(source.target, Target::Epic(_)) && self.starting.contains(&source.uid)
    }

    fn observation(&self, scan: bool) -> Observation {
        Observation {
            started: Instant::now(),
            index: self.activity_index.clone(),
            watched: self
                .launch_sources
                .values()
                .filter(|s| scan && !matches!(s.target, Target::Steam(_)) && !self.preparing_epic(s))
                .cloned()
                .collect(),
        }
    }

    // Share the account and AppID observed together by the background watcher.
    // If it stalls, a stale zero must not make DASH announce a running game.
    pub(super) fn needs_steam_presence(&self, app: u32, at: Instant) -> bool {
        self.steam_game != app
            && self
                .steam_observed_at
                .is_some_and(|t| at.saturating_duration_since(t) < POLL * 2)
    }

    pub(super) fn observed_game(&self, game: &Game) -> bool {
        self.external_games.iter().any(|seen| {
            seen.uid == game.uid && game.sources.iter().any(|s| seen.matches(&game.uid, s))
        })
    }

    pub(crate) fn launched_source(&self, game: &Game, source: &Launch) -> bool {
        self.playing.contains(&game.uid)
            && !self.starting.contains(&game.uid)
            && self.launch_sources.get(&game.uid).map_or_else(
                || game.sources.len() == 1,
                |live| live.matches(&game.uid, source),
            )
    }

    // The visible card may have several installations. Its current selection
    // need not be the copy that owns the foreground window.
    pub(crate) fn observed_source(&self, game: &Game, source: &Launch) -> bool {
        self.external_games
            .iter()
            .any(|live| live.matches(&game.uid, source))
    }

    fn set_observed(&mut self, next: Active) -> bool {
        if self.external_games == next {
            return false;
        }
        self.external_games = next;
        self.activity_generation = self.activity_generation.wrapping_add(1);
        true
    }
}

impl Launcher {
    // A card can combine installations. File operations may proceed alongside
    // another copy only when every active source is known and disjoint. The
    // worker must still recheck actual processes before publishing any files.
    pub(crate) fn game_files_in_use(
        &self,
        game: &Game,
        target: &Target,
        directory: &std::path::Path,
    ) -> bool {
        use crate::native::activity_index::normalized;
        let rt = &self.rt;
        if rt.starting.contains(&game.uid) {
            return true;
        }
        let conflicts = |active: &Launch| {
            target == &active.target
                || normalized(directory).zip(normalized(&active.dir)).is_none_or(|(a, b)| {
                    a.starts_with(&b) || b.starts_with(&a)
                })
        };
        let unknown_or_busy = |live: &Source| {
            game.sources.iter().find(|s| live.matches(&game.uid, s)).is_none_or(conflicts)
        };
        if rt.playing.contains(&game.uid)
            && rt.launch_sources.get(&game.uid).is_none_or(unknown_or_busy)
        {
            return true;
        }
        if rt.external_games.iter().any(|live| live.uid == game.uid && unknown_or_busy(live)) {
            return true;
        }
        // Steam's activity signal carries only an AppID, never a path. Even a
        // different Steam account can own a process using these files.
        if rt.steam_game != 0 {
            let steam = Target::Steam(rt.steam_game);
            let mut found = false;
            for source in game.sources.iter().filter(|s| s.target == steam) {
                if conflicts(source) {
                    return true;
                }
                found = true;
            }
            if target == &steam || (!found && game.steam == rt.steam_game) {
                return true;
            }
        }
        false
    }

    pub(crate) fn playing_source(&self, g: &Game, source: &Launch) -> bool {
        let rt = &self.rt;
        if let Target::Steam(id) = &source.target {
            if rt.launched_source(g, source) {
                return !rt.other_steam_user(*id, rt.steam.id)
                    || rt.steam_launches.get(&g.uid).is_some_and(|&(app, slot)| {
                        app == *id
                            && rt
                                .all_steam()
                                .find(|s| s.generation == slot)
                                .and_then(|s| s.id)
                                .is_some_and(|owner| !rt.other_steam_user(*id, Some(owner)))
                    });
            }
            return *id != 0 && *id == g.steam && rt.steam_game == *id && rt.own_steam_activity();
        }
        rt.launched_source(g, source) || rt.observed_source(g, source)
    }

    pub(super) fn replace_activity_index(
        &mut self,
        xbox: HashMap<Target, PathBuf>,
        same_profile: bool,
    ) {
        let rt = &mut self.rt;
        let remaining = if same_profile {
            rt.external_games
                .iter()
                .filter(|old| {
                    (!matches!(old.target, Target::Xbox(_))
                        || xbox
                            .get(&old.target)
                            .is_some_and(|p| Some(p) == rt.xbox_executables.get(&old.target)))
                        && self.games.iter().any(|game| {
                            game.uid == old.uid
                                && game
                                    .sources
                                    .iter()
                                    .any(|source| old.matches(&game.uid, source))
                        })
                })
                .cloned()
                .collect()
        } else {
            Active::default()
        };
        rt.set_observed(remaining);
        rt.activity_index = Arc::new(Index::new(&self.games, &xbox));
        rt.xbox_executables = xbox;
        self.clear_overlay_gap();
    }

    fn publish_observation(
        &mut self,
        observation: &Observation,
        steam: (u32, u32),
        observed: Option<Active>,
        cx: &mut Cx,
    ) {
        // A report may have been replaced while Windows was enumerating
        // processes. Never apply the previous profile's associations.
        if !Arc::ptr_eq(&observation.index, &self.rt.activity_index) || self.needs_welcome() {
            return;
        }
        let (id, client_user) = steam;
        // Check both ends of the asynchronous scan. An EXE which exited
        // during enumeration must not reappear as an external game. Another
        // installation of the same title is a separate observation.
        let observed = observed.map(|mut next| {
            next.retain(|source| {
                !observation.watched.contains(source)
                    && (self.rt.launch_sources.get(&source.uid) != Some(source)
                        || self.rt.preparing_epic(source))
            });
            next
        });
        self.note_overlay_sample(id, client_user, observed.as_ref());
        if let Some(next) = observed {
            let entered = next.iter().any(|source| {
                !self.rt.external_games.contains(source)
                    && !self.rt.playing.contains(&source.uid)
                    && self
                        .games
                        .iter()
                        .any(|g| g.uid == source.uid && self.visible(g))
            });
            if self.rt.set_observed(next) {
                if entered {
                    self.slide = 0;
                    self.studio.home_tab = HomeTab::Recent;
                }
                self.wake_transfers();
                cx.notify();
            }
        }
        self.rt
            .background_games
            .observe_external(id != 0 || !self.rt.external_games.is_empty());
        self.rt.steam_observed_at = Some(observation.started);
        if self.set_steam_activity(id, client_user) {
            self.wake_transfers();
            cx.notify();
        }
        self.update_auto_pause(cx);
    }

    pub(super) fn watch_activity(cx: &mut Cx) {
        let mut last_scan: Option<Instant> = None;
        cx.spawn(async move |weak, cx| loop {
            let plan = weak.update(cx, |app, _| {
                if app.needs_welcome() {
                    app.clear_overlay_gap();
                    app.rt.set_observed(Active::default());
                    app.rt.background_games.observe_external(false);
                    return None;
                }
                let scan = game_window::scan_external_now(
                    app.rt.background_games.closing(),
                    !app.rt.playing.is_empty(),
                    !app.rt.external_games.is_empty()
                        || app.overlay_waiting_for_external()
                        || app.rt.launch_sources.values().any(|s| app.rt.preparing_epic(s)),
                    last_scan.map(|t| t.elapsed()),
                );
                Some((app.rt.observation(scan), scan))
            });
            match plan {
                Err(_) => break,
                Ok(None) => {}
                Ok(Some((observation, scan))) => {
                    let (observation, steam, observed) = cx
                        .background_executor()
                        .spawn(async move {
                            let steam = native::steam_activity();
                            let observed = scan.then(|| observation.index.sample());
                            (observation, steam, observed)
                        })
                        .await;
                    if scan {
                        last_scan = Some(Instant::now());
                    }
                    if weak
                        .update(cx, |app, cx| {
                            app.publish_observation(&observation, steam, observed, cx)
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
            cx.background_executor().timer(POLL).await;
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn steam_presence_requires_a_recent_sample_and_yields_to_the_client() {
        let mut rt = Runtime::default();
        let now = Instant::now();
        assert!(!rt.needs_steam_presence(42, now));
        rt.steam_observed_at = Some(now);
        assert!(rt.needs_steam_presence(42, now + POLL));
        assert!(!rt.needs_steam_presence(42, now + POLL * 2));
        rt.steam_game = 42;
        assert!(!rt.needs_steam_presence(42, now));
    }

    #[gpui::test]
    fn file_operations_require_a_provably_separate_copy(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |a, _| {
            let uid = a.games[0].uid.clone();
            let steam = Launch {
                target: Target::Steam(44),
                dir: r"D:\Games\Demo".into(),
                bytes: 42,
            };
            let epic = Launch {
                target: Target::Epic("sample".into()),
                dir: r"D:\Games\Demo-Epic".into(),
                bytes: 42,
            };
            a.games[0].sources = vec![epic.clone(), steam.clone()];
            a.games[0].steam = 44;
            let busy = |a: &Launcher, s: &Launch| a.game_files_in_use(&a.games[0], &s.target, &s.dir);
            a.rt.steam_game = 44;
            assert!(busy(a, &steam));
            assert!(!busy(a, &epic));
            for path in [r"D:\Games", r"d:/games/demo", r"\\?\D:\Games\Demo\Bin", "", r"..\Demo"] {
                assert!(a.game_files_in_use(&a.games[0], &epic.target, std::path::Path::new(path)));
            }
            a.rt.external_games.insert(Source::new(&uid, &epic));
            assert!(busy(a, &epic));
            a.rt.steam_game = 0;
            assert!(!busy(a, &steam));
            a.rt.external_games.clear();
            a.rt.playing.insert(uid.clone());
            assert!(busy(a, &steam)); // No launch source recorded.
            a.rt.launch_sources.insert(uid.clone(), Source::new(&uid, &epic));
            assert!(!busy(a, &steam));
            assert!(busy(a, &epic));
            a.rt.starting.insert(uid.clone());
            assert!(busy(a, &steam));
            a.rt.starting.remove(&uid);
            a.games[0].sources.remove(0);
            assert!(busy(a, &steam)); // Launch source stale after a rescan.
        });
    }

    #[gpui::test]
    fn activity_snapshot_is_scoped_to_library_and_does_not_create_a_launch(
        cx: &mut gpui::TestAppContext,
    ) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |a, cx| {
            let uid = a.games[0].uid.clone();
            let xbox = Launch {
                target: Target::Xbox("Family!Game".into()),
                dir: r"D:\XboxGames\Example\Content".into(),
                bytes: 42,
            };
            let local = Launch {
                target: Target::File(r"D:\Tools\Example.exe".into()),
                dir: r"D:\Tools".into(),
                bytes: 42,
            };
            let epic = Launch {
                target: Target::Epic("sample".into()),
                dir: r"D:\Games\Example".into(),
                bytes: 42,
            };
            a.games[0].sources = vec![epic.clone(), xbox.clone(), local.clone()];
            let map = HashMap::from([(xbox.target.clone(), xbox.dir.join("Example.exe"))]);
            a.replace_activity_index(map.clone(), false);
            let first = a.rt.observation(true);
            let seen = Active::from([Source::new(&uid, &xbox)]);
            let previous = a.rt.prefs.played.get(&uid).map(|p| p.sessions);
            a.rt.prefs.hidden.insert(uid.clone());
            a.slide = 3;
            a.publish_observation(&first, (0, 0), Some(seen.clone()), cx);
            assert_eq!(a.slide, 3);
            a.rt.prefs.hidden.remove(&uid);
            assert!(a.rt.background_games.active());
            assert!(a.is_playing(&a.games[0]));
            assert!(a.playing_source(&a.games[0], &xbox));
            assert!(!a.playing_source(&a.games[0], &local));
            assert!(!a.playing_source(&a.games[0], &epic));
            assert!(a.rt.playing.is_empty());
            assert_eq!(a.rt.prefs.played.get(&uid).map(|p| p.sessions), previous);
            let revision = a.rt.activity_generation;
            a.publish_observation(&first, (0, 0), Some(seen.clone()), cx);
            assert_eq!(a.rt.activity_generation, revision);
            a.publish_observation(
                &first,
                (0, 0),
                Some(Active::from([Source::new(&uid, &local)])),
                cx,
            );
            assert_ne!(a.rt.activity_generation, revision);
            assert_eq!(a.slide, 0);
            assert!(!a.playing_source(&a.games[0], &xbox));
            assert!(a.playing_source(&a.games[0], &local));
            a.replace_activity_index(map.clone(), true);
            assert!(a.playing_source(&a.games[0], &local));
            a.replace_activity_index(map, false);
            a.publish_observation(&first, (42, 0), Some(seen), cx);
            assert_eq!(a.rt.steam_game, 0);
            assert!(a.rt.external_games.is_empty());
            assert!(!a.is_playing(&a.games[0]));
            let current = a.rt.observation(true);
            a.publish_observation(&current, (0, 0), Some(Active::new()), cx);
            assert!(a.rt.background_games.active());
            a.publish_observation(&current, (0, 0), Some(Active::new()), cx);
            assert!(!a.rt.background_games.active());
        });
    }

    #[gpui::test]
    fn pending_epic_start_yields_to_an_external_process_in_the_same_copy(
        cx: &mut gpui::TestAppContext,
    ) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let uid = a.games[i].uid.clone();
            let epic = Launch {
                target: Target::Epic("sample".into()),
                dir: r"D:\Games\Example".into(),
                bytes: 42,
            };
            let source = Source::new(&uid, &epic);
            a.games[i].owned = true;
            a.games[i].sources = vec![epic.clone()];
            a.rt.profile_key = 42;
            a.rt.steam.id = Some(42);
            a.rt.starting.insert(uid.clone());
            a.rt.playing.insert(uid.clone());
            a.rt.pending.insert(uid.clone(), 1);
            a.rt.launch_sources.insert(uid.clone(), source.clone());
            let preparing = a.rt.background_games.begin();
            assert!(a.epic_launch_current(42, &uid, &epic));
            let scan = a.rt.observation(true);
            a.publish_observation(&scan, (0, 0), Some(Active::from([source])), cx);
            assert!(!a.epic_launch_current(42, &uid, &epic));
            assert!(a.playing_source(&a.games[i], &epic));
            assert!(!a.rt.launched_source(&a.games[i], &epic));
            a.rt.pending.remove(&uid);
            a.rt.starting.remove(&uid);
            a.rt.end_launch(&uid);
            drop(preparing);
            assert!(a.rt.background_games.active());
            assert!(a.playing_source(&a.games[i], &epic));
        });
    }

    #[gpui::test]
    fn activity_local_launch_never_inherits_a_different_copy(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |a, cx| {
            let uid = a.games[0].uid.clone();
            let chosen = Launch {
                target: Target::File(r"D:\Games\A\A.exe".into()),
                dir: r"D:\Games\A".into(),
                bytes: 3,
            };
            let other = Launch {
                target: Target::Steam(44),
                dir: r"D:\Steam\common\A".into(),
                bytes: 3,
            };
            a.games[0].steam = 44;
            a.games[0].sources = vec![other.clone(), chosen.clone()];
            let before = a.rt.observation(true);
            a.rt.playing.insert(uid.clone());
            a.rt.launch_sources
                .insert(uid.clone(), Source::new(&uid, &chosen));
            let sample = Active::from([Source::new(&uid, &chosen)]);
            a.publish_observation(&before, (0, 0), Some(sample.clone()), cx);
            assert!(a.rt.external_games.is_empty());
            assert!(a.playing_source(&a.games[0], &chosen));
            assert!(!a.playing_source(&a.games[0], &other));
            assert!(!a.rt.active_capture_owner(44, &uid));
            let during = a.rt.observation(true);
            a.rt.end_launch(&uid);
            assert!(a.rt.launch_sources.is_empty());
            a.publish_observation(&during, (0, 0), Some(sample.clone()), cx);
            assert!(!a.rt.background_games.active());
            assert!(!a.is_playing(&a.games[0]));
            // A new launch of this copy after exit is visible immediately.
            let after = a.rt.observation(true);
            a.publish_observation(&after, (0, 0), Some(sample), cx);
            assert!(a.playing_source(&a.games[0], &chosen));
        });
    }
}
