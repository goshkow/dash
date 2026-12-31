//! One presentation per accepted launch, including the Steam queue and handoff.
use super::*;

pub(crate) struct Splash {
    pub uid: String,
    profile: u64,
    dismissed: bool,
    pub index: usize,
    pub origin: Option<[f32; 5]>,
    pub started: Instant,
    pub elapsed: f32,
    pub banner_at: Option<f32>,
    pub logo_at: Option<f32>,
}

impl Launcher {
    pub(crate) fn begin_couch_splash(&mut self, uid: &str) {
        let state = &self.rt.couch;
        if !state.active {
            return;
        }
        let profile = self.rt.profile_key;
        // The probe hands the same request back to execute_source synchronously.
        // Preserve both animation progress and a manual dismissal across it.
        if state
            .splash
            .as_ref()
            .is_some_and(|s| s.profile == profile && s.uid == uid)
        {
            return;
        }
        let Some(index) = self
            .games
            .iter()
            .position(|g| g.uid == uid && !self.hidden(g))
        else {
            return;
        };
        let origin = state.painted_tile.get().and_then(|(i, frame)| {
            (i == index && matches!(state.focused(), Some(Entry::Game(_, id)) if id == uid))
                .then_some(frame)
        });
        self.rt.couch.splash = Some(Splash {
            uid: uid.to_owned(),
            profile,
            dismissed: false,
            index,
            origin,
            started: Instant::now(),
            elapsed: 0.,
            banner_at: None,
            logo_at: None,
        });
    }

    pub(crate) fn active_couch_splash(&self) -> Option<&Splash> {
        self.rt
            .couch
            .splash
            .as_ref()
            .filter(|s| !s.dismissed && s.profile == self.rt.profile_key)
    }

    pub(crate) fn couch_splash_uid(&self) -> Option<&str> {
        self.active_couch_splash().map(|s| s.uid.as_str())
    }

    pub(crate) fn end_couch_splash(&mut self, uid: &str) -> bool {
        self.rt.couch.splash.take_if(|s| s.uid == uid).is_some()
    }

    pub(crate) fn sync_couch_splash(&mut self) -> bool {
        let Some(s) = &self.rt.couch.splash else {
            return false;
        };
        // A rescan can move a game to another row while the client starts.
        let i = if self.games.get(s.index).is_some_and(|g| g.uid == s.uid) {
            Some(s.index)
        } else {
            self.games.iter().position(|g| g.uid == s.uid)
        };
        if s.profile != self.rt.profile_key
            || (!self.rt.playing.contains(&s.uid) && !self.rt.starting.contains(&s.uid))
            || i.is_none_or(|i| self.hidden(&self.games[i]))
        {
            self.rt.couch.splash = None;
            return false;
        }
        let interrupt = self.popup != D::None || self.agreement.is_some() || self.quick_open();
        let s = self.rt.couch.splash.as_mut().unwrap();
        s.index = i.unwrap();
        s.dismissed |= interrupt;
        !s.dismissed
    }

    pub(super) fn couch_splash_input(&mut self, key: Option<Pad>, cx: &mut Cx) -> bool {
        if self.couch_splash_uid().is_none() {
            return false;
        }
        if matches!(key, Some(Pad::B | Pad::Back)) {
            // Return to the exact page without cancelling or killing the game.
            self.rt.couch.splash.as_mut().unwrap().dismissed = true;
            cx.notify();
        }
        true
    }
}
