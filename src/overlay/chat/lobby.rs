//! A lobby belongs to a single live Steam game and chat. Only Steam presence
//! can supply its ID. Neither message text nor a previous dialog can do so.
use super::*;
use dash_cm::{FriendAction, Lobby, RunCommand, SocialError};

const WAIT: Duration = Duration::from_secs(8);
const REVIEW: Duration = Duration::from_secs(45);
const CHANGED: &str = "Лобби изменилось. Проверьте его снова.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::overlay) struct Reviewed {
    lobby: Lobby,
    external: bool,
}

#[derive(Clone, Copy)]
pub(in crate::overlay) enum Action {
    Check,
    Dismiss(Instant),
    Invite(Instant, Reviewed),
    Join((u32, u32), Lobby),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::overlay) enum State<L = Reviewed> {
    Idle,
    Checking(Instant),
    Review(Instant, L),
    Sending(Instant),
    Notice(Instant, bool, &'static str),
    #[cfg(feature = "previews")]
    Example,
}

impl<L: Copy + Eq> State<L> {
    pub(in crate::overlay) fn can_check(self) -> bool {
        matches!(self, Self::Idle)
    }

    fn dismiss(&mut self, ticket: Option<Instant>) -> bool {
        match *self {
            Self::Idle | Self::Sending(_) => return false,
            Self::Checking(t) | Self::Review(t, _) | Self::Notice(t, ..)
                if ticket.is_some_and(|expected| expected != t) =>
            {
                return false
            }
            _ => {}
        }
        *self = Self::Idle;
        true
    }

    fn fail(message: &'static str) -> Self {
        Self::Notice(Instant::now(), false, message)
    }

    fn advance(self, now: Instant, observed: Option<L>) -> Self {
        match self {
            Self::Checking(started) if now.duration_since(started) >= WAIT => {
                Self::fail("Steam не подтвердил лобби. Проверьте лобби и статус в игре.")
            }
            Self::Checking(started) => observed.map_or(self, |l| Self::Review(started, l)),
            Self::Review(started, lobby)
                if now.duration_since(started) >= REVIEW || observed != Some(lobby) =>
            {
                Self::fail(CHANGED)
            }
            Self::Notice(t, ..) if now.duration_since(t) >= WAIT => Self::Idle,
            _ => self,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn review_never_tracks_another_room_or_survives_its_deadline() {
        let opened = Instant::now();
        let checking = State::Checking(opened);
        assert!(checking.advance(opened, None) == checking);
        let confirmed = checking.advance(opened, Some(1));
        assert!(confirmed == State::Review(opened, 1));
        assert!(matches!(
            checking.advance(opened + WAIT, Some(2)),
            State::Notice(_, false, _)
        ));
        for (now, seen) in [
            (opened, Some(2)),
            (opened, None),
            (opened + REVIEW, Some(1)),
        ] {
            let expired = confirmed.advance(now, seen);
            assert!(matches!(expired, State::Notice(_, false, _)));
            assert!(!expired.can_check());
        }
    }

    #[test]
    fn stale_cancel_cannot_approve_or_clear_the_next_invitation() {
        let opened = Instant::now();
        let mut current = State::Review(opened + WAIT, 2);
        assert!(!current.dismiss(Some(opened)));
        assert!(!current.can_check());
        assert!(current.dismiss(None) && current.can_check());
        let mut sent = State::Sending(opened);
        assert!(!sent.dismiss(Some(opened)));
        assert!(sent.advance(opened + REVIEW, Some(1)) == sent);
        assert!(!sent.can_check());
    }
}

impl Panel {
    pub(super) fn back_from_chat(&mut self) {
        if !self
            .chat
            .dialog
            .as_mut()
            .is_some_and(|d| d.invite.dismiss(None))
        {
            self.chat.close();
        }
    }

    pub(in crate::overlay) fn steam_dialog_game(
        &self,
        app: &Launcher,
        d: &Dialog,
    ) -> Option<usize> {
        let peer = d.target.peer;
        if peer.0 != Store::Steam || self.session.store != Store::Steam || !d.bound_to(app) {
            return None;
        }
        let i = self.session.game(app)?;
        let g = &app.games[i];
        #[cfg(feature = "previews")]
        if app.demo
            && matches!(
                app.snapshot.as_deref(),
                Some("overlay-invite" | "overlay-join")
            )
        {
            return Some(i);
        }
        (!app.demo
            && !app.rt.loading
            && app.rt.selected_profile_key() == self.session.profile
            && app.rt.steam.id == Some(self.session.profile)
            && app.public_game(g)
            && album::unambiguous_source(g.steam, &g.sources)
            && app.rt.active_capture_owner(g.steam, &g.uid)
            && app.can_message(peer))
        .then_some(i)
    }

    // Refresh only the visible friend when entering their in-game chat.
    // Looking up our own lobby is a separate, explicit action.
    pub(super) fn refresh_friend_lobby(&self, app: &Launcher) {
        if cfg!(any(test, feature = "previews")) || app.demo {
            return;
        }
        if let Some(d) = self
            .current_chat(app)
            .filter(|d| self.steam_dialog_game(app, d).is_some())
        {
            app.rt
                .steam
                .send(RunCommand::RequestFriendData(vec![d.target.peer.1]));
        }
    }

    fn invite_blocker(&self, app: &Launcher, i: usize) -> Option<&'static str> {
        let rt = &app.rt;
        let g = &app.games[i];
        if rt.accounts.steam_status(self.session.profile) == dash_cm::Status::Invisible {
            return Some("В режиме «Невидимка» приглашения недоступны.");
        }
        if !rt.prefs.steam_playing.permits(true) {
            return Some("В настройках DASH скрыта игровая активность Steam.");
        }
        if !rt
            .owners(&crate::Target::Steam(g.steam))
            .contains(&rt.steam.generation)
        {
            return Some("Steam не подтвердил лицензию этого аккаунта.");
        }
        if rt.starting.contains(&g.uid) {
            return Some("Дождитесь запуска игры.");
        }
        None
    }

    fn observed_lobby(&self, app: &Launcher, d: &Dialog, since: Instant) -> Option<Reviewed> {
        let i = self.steam_dialog_game(app, d)?;
        if self.invite_blocker(app, i).is_some() {
            return None;
        }
        let api = app.rt.steam.social.as_ref()?;
        let g = &app.games[i];
        let external = !app.rt.playing.contains(&g.uid);
        let lobby = if external {
            api.external_lobby_since(self.session.profile, since, native::steam_activity())?
        } else {
            let lobby = api.lobby_since(since)?;
            if app.lobby_game(lobby)?.uid != g.uid {
                return None;
            }
            lobby
        };
        (lobby.app == g.steam).then_some(Reviewed { lobby, external })
    }

    pub(super) fn update_invitation(&mut self, app: &Launcher) {
        let Some(d) = &self.chat.dialog else { return };
        let observed = match d.invite {
            State::Checking(t) | State::Review(t, _) => self.observed_lobby(app, d, t),
            State::Notice(..) => None,
            _ => return,
        };
        let next = d.invite.advance(Instant::now(), observed);
        if let Some(d) = &mut self.chat.dialog {
            d.invite = next;
        }
    }

    // dialog_command has already validated window focus and the conversation
    // ticket. Recheck the process, account and lobby at the point of use.
    pub(super) fn lobby_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if let Action::Dismiss(t) = action {
            if let Some(d) = &mut self.chat.dialog {
                d.invite.dismiss(Some(t));
            }
            return;
        }
        let app = self.owner.read(cx);
        let Some(d) = self.current_chat(app) else {
            return;
        };
        if app.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let Some(i) = self.steam_dialog_game(app, d) else {
            return;
        };
        let ticket = d.ticket;
        let peer = d.target.peer.1;
        let owner = self.session.profile;
        if !self
            .game
            .matches_game(&self.session, &app.rt.overlay.watch.games)
        {
            return;
        }
        let mut request = None;
        let next = match action {
            Action::Check if d.invite.can_check() => {
                let opened = Instant::now();
                let g = &app.games[i];
                if let Some(message) = self.invite_blocker(app, i) {
                    State::fail(message)
                } else if !app.rt.playing.contains(&g.uid)
                    && native::steam_activity() != (g.steam, owner as u32)
                {
                    State::fail("Игра или аккаунт Steam изменились.")
                } else if app
                    .rt
                    .steam
                    .send(RunCommand::RequestFriendData(vec![owner]))
                {
                    State::Checking(opened)
                } else {
                    State::fail("Нет связи со Steam.")
                }
            }
            Action::Join(stamp, lobby) if d.invite.can_check() => {
                let rows = &d.thread.rows;
                let target = rows
                    .binary_search_by_key(&stamp, |m| (m.timestamp, m.ordinal))
                    .ok()
                    .and_then(|n| app.overlay_join_target(i, peer, &rows[n]));
                if target == Some(lobby)
                    && native::steam_activity() == (lobby.app, owner as u32)
                    && self
                        .owner
                        .update(cx, |app, cx| app.join_running_steam(owner, peer, lobby, cx))
                {
                    State::Notice(
                        Instant::now(),
                        true,
                        "Запрашиваем вход в лобби через Steam…",
                    )
                } else {
                    State::fail(CHANGED)
                }
            }
            Action::Invite(started, review) if d.invite == State::Review(started, review) => {
                let checked = d
                    .invite
                    .advance(Instant::now(), self.observed_lobby(app, d, started));
                if checked != d.invite {
                    checked
                } else if let Some(response) = app.rt.steam.social.as_ref().and_then(|api| {
                    if !review.external {
                        return api.submit(owner, peer, FriendAction::Invite(review.lobby));
                    }
                    let game = self.game;
                    let session = self.session.clone();
                    let games = app.rt.overlay.watch.games.clone();
                    api.submit_external_invite(owner, peer, review.lobby, started, move || {
                        if game.matches_game(&session, &games) {
                            native::steam_activity()
                        } else {
                            (0, 0)
                        }
                    })
                }) {
                    request = Some(cx.spawn(async move |panel, cx| {
                        let (sent, text) = match response.await {
                            Ok(Ok(())) => (true, "Запрос передан Steam. Доставка не подтверждена."),
                            Ok(Err(SocialError::Changed)) => (false, CHANGED),
                            Ok(Err(SocialError::Rejected(_))) => {
                                (false, "Steam отклонил приглашение.")
                            }
                            _ => (false, "Steam не подтвердил отправку. Повтора не было."),
                        };
                        let _ = panel.update(cx, |p, cx| {
                            if let Some(d) = p.chat.dialog.as_mut().filter(|d| {
                                d.ticket == ticket
                                    && d.invite == State::Sending(started)
                                    && d.bound_to(p.owner.read(cx))
                            }) {
                                d.invite = State::Notice(Instant::now(), sent, text);
                                cx.notify();
                            }
                        });
                    }));
                    State::Sending(started)
                } else {
                    State::fail("Не удалось передать запрос Steam.")
                }
            }
            _ => return,
        };
        if let Some(d) = &mut self.chat.dialog {
            d.invite = next;
            d.invite_request = request;
        }
    }
}
