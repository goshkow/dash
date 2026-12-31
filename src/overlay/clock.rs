//! In-memory clocks. A read computes elapsed time from a monotonic timestamp, so a
//! closed panel needs no rendering, wall-clock arithmetic or dedicated timer task.
use super::{chat, Candidate, Cx, Launcher, Session, Surface};
use std::time::{Duration, Instant};

pub(super) const PRESETS: [u8; 4] = [5, 15, 30, 60];

#[derive(Clone, Copy)]
pub(super) enum Command {
    Select(u8),
    ToggleTimer,
    ResetTimer,
    ToggleWatch,
    ResetWatch,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Watch {
    accumulated: Duration,
    since: Option<Instant>,
}

impl Watch {
    pub(super) fn elapsed(self, now: Instant) -> Duration {
        self.accumulated.saturating_add(
            self.since
                .map_or(Duration::ZERO, |t| now.saturating_duration_since(t)),
        )
    }

    pub(super) fn running(self) -> bool {
        self.since.is_some()
    }

    pub(super) fn idle(self) -> bool {
        !self.running() && self.accumulated.is_zero()
    }

    fn toggle(&mut self, now: Instant) {
        if self.running() {
            self.accumulated = self.elapsed(now);
            self.since = None;
        } else {
            self.since = Some(now);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Clocks {
    pub(super) minutes: u8,
    pub(super) timer: Watch,
    pub(super) stopwatch: Watch,
}

impl Default for Clocks {
    fn default() -> Self {
        Self {
            minutes: 15,
            timer: Watch::default(),
            stopwatch: Watch::default(),
        }
    }
}

impl Clocks {
    pub(super) fn limit(self) -> Duration {
        Duration::from_secs(u64::from(self.minutes) * 60)
    }

    pub(super) fn remaining(self, now: Instant) -> Duration {
        self.limit().saturating_sub(self.timer.elapsed(now))
    }

    pub(super) fn can_select(self, now: Instant) -> bool {
        self.timer.idle() || self.remaining(now).is_zero()
    }

    pub(super) fn apply(&mut self, command: Command, now: Instant) {
        match command {
            Command::Select(minutes) => {
                if PRESETS.contains(&minutes) && self.can_select(now) {
                    self.minutes = minutes;
                    self.timer = Watch::default();
                }
            }
            Command::ToggleTimer => {
                if self.remaining(now).is_zero() {
                    self.timer = Watch::default();
                }
                self.timer.toggle(now);
            }
            Command::ResetTimer => self.timer = Watch::default(),
            Command::ToggleWatch => self.stopwatch.toggle(now),
            Command::ResetWatch => self.stopwatch = Watch::default(),
        }
    }

    /// Latch completion even when the game isn't in front. Never replay a missed alert.
    fn take_alarm(&mut self, now: Instant) -> bool {
        if !self.timer.running() || !self.remaining(now).is_zero() {
            return false;
        }
        self.timer = Watch {
            accumulated: self.limit(),
            since: None,
        };
        true
    }
}

pub(super) struct GameTime {
    session: Session,
    user: u64,
    steam: Option<u64>,
    epic: String,
    launches: u32,
    observed: Instant,
    target: Option<Surface>,
    clocks: Clocks,
    drafts: chat::Drafts,
}

impl GameTime {
    fn new(app: &Launcher, session: &Session, now: Instant) -> Self {
        Self {
            session: session.clone(),
            user: app.rt.user,
            steam: app.rt.steam.id,
            epic: app.rt.egs.id.clone(),
            launches: launches(app, session),
            observed: now,
            target: None,
            clocks: Clocks::default(),
            drafts: chat::Drafts::default(),
        }
    }

    fn current(&self, app: &Launcher) -> bool {
        self.session.profile == app.rt.profile_key
            && self.user == app.rt.user
            && self.steam == app.rt.steam.id
            && self.epic == app.rt.egs.id
            && self.launches == launches(app, &self.session)
    }
}

fn launches(app: &Launcher, session: &Session) -> u32 {
    app.rt
        .prefs
        .played
        .get(&session.uid)
        .map_or(0, |p| p.sessions)
}

fn entry<'a>(app: &'a Launcher, session: &Session) -> Option<&'a GameTime> {
    app.rt
        .overlay
        .times
        .iter()
        .find(|t| t.session == *session && t.current(app))
}

pub(super) fn attached(app: &Launcher, session: &Session, game: Surface) -> bool {
    attached_instance(app, session, game).is_some()
}

pub(super) fn attached_instance(
    app: &Launcher,
    session: &Session,
    game: Surface,
) -> Option<Instant> {
    entry(app, session)
        .filter(|time| time.target == Some(game))
        .map(|time| time.observed)
}

pub(super) fn instance(app: &Launcher, session: &Session) -> Option<Instant> {
    entry(app, session).map(|time| time.observed)
}

pub(super) fn drafts(app: &Launcher, session: &Session) -> chat::Drafts {
    entry(app, session)
        .map(|t| t.drafts.clone())
        .unwrap_or_default()
}

pub(super) fn read(app: &Launcher, session: &Session) -> Clocks {
    if let Some(t) = entry(app, session) {
        return t.clocks;
    }
    #[cfg(feature = "previews")]
    if app.demo && app.snapshot.as_deref() == Some("overlay-time") {
        return Clocks {
            timer: Watch {
                accumulated: Duration::from_secs(372),
                since: Some(Instant::now()),
            },
            stopwatch: Watch {
                accumulated: Duration::from_secs(127),
                since: None,
            },
            ..Default::default()
        };
    }
    Clocks::default()
}

pub(super) fn session_seconds(app: &Launcher, session: &Session) -> Option<u64> {
    if app.demo {
        return Some(32 * 60 + 12);
    }
    if app.rt.playing.contains(&session.uid) {
        if let Some(play) = app.rt.prefs.played.get(&session.uid) {
            return Some(
                play.latest
                    .saturating_add(crate::library::now().saturating_sub(play.last).min(15)),
            );
        }
    }
    // For games started outside DASH we only know how long we have observed them.
    entry(app, session).map(|time| time.observed.elapsed().as_secs())
}

pub(super) fn attach(app: &mut Launcher, session: &Session, game: Surface) -> bool {
    let mut times = std::mem::take(&mut app.rt.overlay.times);
    times.retain(|time| time.current(app));
    let time = match times.iter_mut().find(|time| time.session == *session) {
        Some(time) => time,
        None => {
            times.push(GameTime::new(app, session, Instant::now()));
            times.last_mut().unwrap()
        }
    };
    if time
        .target
        .is_some_and(|previous| !previous.same_process(game))
    {
        *time = GameTime::new(app, session, Instant::now());
    }
    time.target = Some(game);
    let resume = !time.clocks.timer.idle() || !time.clocks.stopwatch.idle();
    app.rt.overlay.times = times;
    resume
}

pub(super) fn command(app: &mut Launcher, session: &Session, command: Command, now: Instant) {
    if session.game(app).is_none() {
        return;
    }
    if let Some(index) = app
        .rt
        .overlay
        .times
        .iter()
        .position(|t| t.session == *session && t.current(app))
    {
        app.rt.overlay.times[index].clocks.apply(command, now);
    }
}

/// Reuse the overlay's 1 Hz game watcher. Reconcile *before* checking expiry so
/// switching users, disabling the overlay or quitting a game cancels the alert.
pub(super) fn tick(app: &mut Launcher, games: &[Candidate], cx: &mut Cx) {
    tick_at(app, games, Instant::now(), Surface::visible_foreground, cx);
}

pub(super) fn tick_at(
    app: &mut Launcher,
    games: &[Candidate],
    now: Instant,
    foreground: impl Fn(Surface) -> bool,
    cx: &mut Cx,
) {
    if app.rt.loading && !app.rt.prefs.disable_overlay {
        return;
    }
    let mut times = std::mem::take(&mut app.rt.overlay.times);
    times.retain(|t| t.current(app) && games.iter().any(|g| g.session == t.session));
    for candidate in games {
        if !times.iter().any(|t| t.session == candidate.session) {
            times.push(GameTime::new(app, &candidate.session, now));
        }
    }
    for time in &mut times {
        if time.clocks.take_alarm(now) && !app.demo {
            if let Some(game) = time.target.filter(|g| foreground(*g)) {
                // A timer uses the top corner. Keep chat delivery and its shortcut active.
                super::layout::remind(game, time.clocks.minutes, cx);
            }
        }
    }
    app.rt.overlay.times = times;
}

#[cfg(test)]
mod tests {
    use super::*;
    use Command::*;

    #[test]
    fn countdown_is_one_shot_after_pause_restart_or_delayed_tick() {
        let now = Instant::now();
        let at = |n| now + Duration::from_secs(n);
        for minutes in PRESETS {
            let mut clocks = Clocks::default();
            clocks.apply(Select(minutes), now);
            let length = minutes as u64 * 60;
            clocks.apply(ToggleTimer, now);
            clocks.apply(Select(30), at(4));
            assert_eq!(clocks.minutes, minutes);
            clocks.apply(ToggleTimer, at(7));
            assert_eq!(clocks.remaining(at(3600)).as_secs(), length - 7);
            assert!(!clocks.take_alarm(at(3600)));
            clocks.apply(ToggleTimer, at(3600));
            assert!(!clocks.take_alarm(at(3600 + length - 8)));
            assert!(clocks.take_alarm(at(3600 + length - 7)));
            assert!(!clocks.take_alarm(at(7200 + length)));
            clocks.apply(ToggleTimer, at(8000 + length));
            assert!(clocks.take_alarm(at(9000 + length * 2)));
            clocks.apply(ResetTimer, at(10000 + length * 2));
            assert_eq!(clocks.remaining(at(20000)).as_secs(), length);
            assert!(!clocks.take_alarm(at(20000)));
        }
    }

    #[test]
    fn watch_keeps_fractional_time_independently_of_countdown() {
        let start = Instant::now();
        let at = |n| start + Duration::from_millis(n);
        let mut clocks = Clocks::default();
        clocks.apply(ToggleTimer, start);
        clocks.apply(ToggleWatch, start);
        clocks.apply(ToggleWatch, at(831));
        clocks.apply(ToggleWatch, at(4231));
        clocks.apply(ResetTimer, at(4250));
        assert_eq!(clocks.stopwatch.elapsed(at(4400)), Duration::from_secs(1));
        clocks.apply(ResetWatch, at(4600));
        assert!(clocks.stopwatch.idle() && clocks.timer.idle());
        assert!(!clocks.take_alarm(at(9_000_000)));
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn reopen_keeps_only_the_same_active_game_and_account(cx: &mut gpui::TestAppContext) {
        use crate::{Launch, Store, Target};
        use gpui::prelude::*;
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, cx| {
            let now = Instant::now();
            let session = |i: usize| Session {
                profile: app.rt.profile_key,
                uid: app.games[i].uid.clone(),
                store: Store::Steam,
            };
            let first = session(0);
            let second = session(1);
            let source = Launch {
                target: Target::Steam(1),
                dir: r"D:\Games\Demo".into(),
                bytes: 42,
            };
            let initial = Candidate::new(first.profile, &app.games[0], &source).unwrap();
            let candidates = [initial];
            tick(app, &candidates, cx);
            assert!(!attach(app, &first, Surface::PREVIEW));
            command(app, &first, Select(5), now);
            command(app, &first, ToggleTimer, now);
            command(app, &first, ToggleWatch, now);
            assert!(!attach(app, &second, Surface::PREVIEW));
            assert!(read(app, &second).stopwatch.idle());
            assert!(attach(app, &first, Surface::PREVIEW));
            let after = now + Duration::from_secs(17);
            assert_eq!(read(app, &first).remaining(after).as_secs(), 283);
            assert_eq!(read(app, &first).stopwatch.elapsed(after).as_secs(), 17);
            app.rt.steam.id = Some(42);
            assert!(read(app, &first).timer.idle());
            tick(app, &candidates, cx);
            app.rt.steam.id = None;
            assert!(!attach(app, &first, Surface::PREVIEW));
            command(app, &first, ToggleWatch, after);
            app.rt
                .prefs
                .played
                .entry(first.uid.clone())
                .or_default()
                .sessions += 1;
            assert!(!attach(app, &first, Surface::PREVIEW));
            command(app, &first, ToggleTimer, after);
            tick(app, &[], cx);
            assert!(app.rt.overlay.times.is_empty());
            assert!(!attach(app, &first, Surface::PREVIEW));
        });
    }
}
