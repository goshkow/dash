//! Invite text identifies a game, never a connection. Lobby joins require
//! a fresh authenticated Steam friend presence for that exact app and owner.
use super::{ChatMessage, Context, Launcher, Messenger, Peer, Session, Store, Target, A, P};
pub(super) use steam_cm_protocol::chat::GameInvite as Invite;

pub(super) trait InviteLabel {
    fn title(&self) -> &'static str;
    fn label(&self) -> String;
}

impl InviteLabel for Invite {
    fn title(&self) -> &'static str {
        if self.remote {
            "Приглашение в Remote Play"
        } else {
            "Приглашение в игру"
        }
    }

    fn label(&self) -> String {
        match self.app {
            Some(id) => format!("{} · Steam #{id}", self.title()),
            None => self.title().to_owned(),
        }
    }
}

#[cfg(test)]
fn message_label(body: &str) -> String {
    Invite::parse(body).map_or_else(|| body.to_owned(), |invite| invite.label())
}

pub(super) fn matching_game(app: &Launcher, appid: u32) -> Option<(usize, &crate::Game)> {
    if appid == 0 || appid == u32::MAX {
        return None;
    }
    // A suggested Steam counterpart on an Epic or local game is not a
    // Steam library entry. A merged game can, however, own both sources.
    let mut matches = app.games.iter().enumerate().filter(|(_, game)| {
        game.steam == appid
            && ((app.demo && game.sources.is_empty() && game.store == Store::Steam)
                || game
                    .sources
                    .iter()
                    .any(|s| s.target == Target::Steam(appid)))
    });
    let (index, game) = matches.next()?;
    if matches.next().is_some() || !app.public_game(game) || game.title.trim().is_empty() {
        return None;
    }

    Some((index, game))
}

// Never bind a button to a list position. Both the chat and the library can
// change between painting a row and completing a click.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct LibraryInvite {
    session: Option<Session>,
    peer: Peer,
    stamp: (u32, u32),
    appid: u32,
    action: InviteAction,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InviteAction {
    Details,
    Play(Option<dash_cm::Lobby>),
    Running(dash_cm::Lobby),
    #[cfg(feature = "previews")]
    Example,
}

fn fresh(now: u64, timestamp: u32) -> bool {
    let stamp = u64::from(timestamp);
    stamp != 0 && stamp <= now.saturating_add(30) && now.saturating_sub(stamp) <= 600
}

fn invitation_action(
    app: &Launcher,
    g: &crate::Game,
    row: &ChatMessage,
    remote: bool,
) -> InviteAction {
    if row.from_local || remote || app.rt.loading || !fresh(crate::library::now(), row.timestamp) {
        return InviteAction::Details;
    }
    #[cfg(feature = "previews")]
    if app.demo
        && app
            .snapshot
            .as_deref()
            .is_some_and(|s| s.starts_with("messenger"))
    {
        return InviteAction::Example;
    }
    let rt = &app.rt;
    let Some((owner, slot)) = app.chat_profile() else {
        return InviteAction::Details;
    };
    if owner != rt.selected_profile_key()
        || !rt.steam.connected()
        || rt.steam.licenses_changing
        || rt.starting.contains(&g.uid)
        || !rt.owners(&Target::Steam(g.steam)).contains(&slot)
    {
        return InviteAction::Details;
    }
    let lobby = rt
        .steam
        .social
        .as_ref()
        .and_then(|s| s.friend_lobby(owner, row.steamid, g.steam));
    if app.game_in_use(g) {
        return lobby
            .filter(|_| rt.steam_game == g.steam && rt.active_capture_owner(g.steam, &g.uid))
            .map_or(InviteAction::Details, InviteAction::Running);
    }
    if app.steam_invite_source(g, g.steam).is_some() {
        InviteAction::Play(lobby)
    } else {
        InviteAction::Details
    }
}

impl Launcher {
    // The overlay can only join its own running Steam game. Keep all the
    // desktop checks for privacy, account, license, age and live presence.
    pub(crate) fn overlay_join_target(
        &self,
        game: usize,
        peer: u64,
        row: &ChatMessage,
    ) -> Option<dash_cm::Lobby> {
        if row.steamid != peer || row.from_local {
            return None;
        }
        let invite = Invite::parse(&row.message)?;
        let (index, g) = matching_game(self, invite.app?)?;
        if index != game {
            return None;
        }
        match invitation_action(self, g, row, invite.remote) {
            InviteAction::Running(lobby) => Some(lobby),
            _ => None,
        }
    }
}

impl Messenger {
    pub(super) fn invite_caption(&self, _app: &Launcher, target: LibraryInvite) -> &'static str {
        match target.action {
            InviteAction::Play(Some(_)) => "Запустить и присоединиться",
            InviteAction::Play(None) => "Играть",
            InviteAction::Running(_) => "Присоединиться через Steam",
            InviteAction::Details => "Об игре",
            #[cfg(feature = "previews")]
            InviteAction::Example => "Запустить и присоединиться",
        }
    }

    pub(super) fn library_invite(
        &self,
        app: &Launcher,
        row: &ChatMessage,
        invite: Invite,
    ) -> Option<(usize, LibraryInvite)> {
        let appid = invite.app.filter(|id| *id != 0)?;
        let peer = (Store::Steam, row.steamid);
        if self.selected != Some(peer) || self.accounts.changed(app, Store::Steam) {
            return None;
        }
        app.peer_index(peer)?;
        let session = if app.demo {
            None
        } else {
            Some(app.chat_profile()?)
        };
        let (index, game) = matching_game(app, appid)?;
        let target = LibraryInvite {
            session,
            peer,
            stamp: (row.timestamp, row.ordinal),
            appid,
            action: invitation_action(app, game, row, invite.remote),
        };
        Some((index, target))
    }

    pub(super) fn open_invite(&self, target: LibraryInvite, cx: &mut Context<Self>) {
        let rows = &self.thread.rows;
        let Ok(index) = rows.binary_search_by_key(&target.stamp, |r| (r.timestamp, r.ordinal))
        else {
            return;
        };
        let row = &rows[index];
        let Some((game, current)) = Invite::parse(&row.message)
            .and_then(|invite| self.library_invite(self.owner.read(cx), row, invite))
        else {
            return;
        };
        if row.from_local || current != target {
            cx.notify();
            return;
        }
        if let Some((owner, slot)) = target.session {
            match target.action {
                InviteAction::Play(lobby) => {
                    let attention = self.owner.update(cx, |app, cx| {
                        app.execute_invitation(game, target.appid, slot, lobby, cx);
                        cx.notify();
                        matches!(app.popup, crate::Popup::Notice | crate::Popup::SteamSetup)
                            || app.agreement.is_some()
                    });
                    if attention {
                        self.focus_launcher(cx);
                    }
                    return;
                }
                InviteAction::Running(lobby) => {
                    self.owner.update(cx, |app, cx| {
                        app.join_running_steam(owner, target.peer.1, lobby, cx)
                    });
                    return;
                }
                _ => {}
            }
        }
        self.owner.update(cx, |app, cx| {
            if app.rt.couch.active {
                app.end_couch(cx);
            }
            // DASH distinguishes store and library details by the previous page.
            if matches!(app.page, P::Shop | P::Wishlist | P::Sale(_))
                || matches!(app.page, P::Game(i) if app.on_store_product(i))
            {
                app.goto(P::Games);
            }
            app.act(A::Go(P::Game(game)), cx);
        });
        self.focus_launcher(cx);
    }

    // A keyboard shortcut should never silently select an older, off-screen card.
    pub(super) fn shortcut_row(&self) -> Option<&ChatMessage> {
        if self.find.is_some()
            || self.searching
            || self.pad.typing
            || !self.thread.scroll.is_following_tail()
        {
            return None;
        }
        self.thread.rows.last().filter(|row| !row.from_local)
    }

    pub(super) fn open_latest_invite(&self, cx: &mut Context<Self>) {
        // A newly received lobby, account or message must not silently
        // change what Ctrl+G will do between a paint and the keystroke.
        if let Some(target) = self.thread.visible_invite.get().filter(|target| {
            self.shortcut_row()
                .is_some_and(|row| target.stamp == (row.timestamp, row.ordinal))
        }) {
            self.open_invite(target, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "previews")]
    use {crate::runtime::Runtime, gpui::AppContext, std::time::Instant};

    #[cfg(feature = "previews")]
    fn incoming(steamid: u64) -> ChatMessage {
        ChatMessage {
            steamid,
            from_local: false,
            timestamp: 30,
            ordinal: 2,
            message: r#"[gameinvite connect=" appid=1091500" appid=1808500][/gameinvite]"#.into(),
        }
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn invite_rechecks_profile_privacy_source_and_session(cx: &mut gpui::TestAppContext) {
        const USER: u64 = 0x0110_0001_0000_0001;
        let row = incoming(USER + 1);
        let peer = (Store::Steam, row.steamid);
        let invite = Invite::parse(&row.message).unwrap();
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = false;
            app.rt = Runtime::preview();
            app.rt.contacts[0].id = peer.1;
            app.rt.steam.id = Some(USER);
            app.rt.user = USER;
            app.rt.profile_key = USER;
            app
        });
        let chat = cx.new(|cx| Messenger::build(owner.clone(), cx));
        chat.update(cx, |chat, cx| {
            chat.validate(owner.read(cx));
            chat.select(Some(peer), owner.read(cx));
            let target = owner.update(cx, |app, _| {
                let resolve = |app: &Launcher| chat.library_invite(app, &row, invite);
                let uid = app.games[0].uid.clone();
                app.games[0].store = Store::Epic;
                app.games[0].sources.push(crate::model::Launch {
                    target: Target::Steam(1091500),
                    dir: Default::default(),
                    bytes: 0,
                });
                assert!(resolve(app).is_none());
                app.games[0].sources[0].target = Target::Steam(1808500);
                let (_, target) = resolve(app).unwrap();
                app.rt.prefs.hidden.insert(uid.clone());
                assert!(resolve(app).is_none());
                app.rt.prefs.hidden.remove(&uid);
                app.rt.prefs.private.insert(uid.clone());
                assert!(resolve(app).is_none());
                app.rt.prefs.private.remove(&uid);
                app.rt.profile_key = USER + 2;
                assert!(resolve(app).is_none());
                app.rt.profile_key = USER;
                app.rt.steam.generation += 1;
                target
            });
            // Same peer, game and message after a reconnect, but an old button.
            chat.validate(owner.read(cx));
            chat.select(Some(peer), owner.read(cx));
            chat.thread.merge(peer.1, &[row]);
            chat.open_invite(target, cx);
            assert!(owner.read(cx).page == P::Home);
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn invite_shortcut_opens_only_the_matching_page_and_keeps_draft(cx: &mut gpui::TestAppContext) {
        let peer = (Store::Steam, 41);
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = Runtime::preview();
            app.rt.contacts[0].id = peer.1;
            app.rt.steam.messages.insert(peer.1, vec![incoming(peer.1)]);
            app
        });
        owner.update(cx, |app, cx| app.open_messenger(peer.0, peer.1, cx));
        cx.run_until_parked();
        let handle = owner.read_with(cx, |app, _| app.rt.messenger.window.unwrap());
        let chat = handle.entity(cx).unwrap();
        chat.update(cx, |chat, cx| {
            let row = &chat.thread.rows[0];
            let invite = Invite::parse(&row.message).unwrap();
            let (_, target) = chat.library_invite(owner.read(cx), row, invite).unwrap();
            chat.thread.visible_invite.set(Some(target));
            chat.thread.rows[0].message = "[invite appid=1091500]".into();
            chat.open_latest_invite(cx);
            assert!(owner.read(cx).page == P::Home);
            chat.open_invite(target, cx);
            assert!(owner.read(cx).page == P::Home);
            chat.thread.rows[0] = incoming(peer.1);
        });
        owner.update(cx, |app, _| {
            app.games.swap(0, 1);
            app.goto(P::Shop);
        });
        cx.simulate_keystrokes(handle.into(), "x ctrl-g");
        chat.read_with(cx, |chat, _| assert_eq!(chat.drafts[&peer].text, "x"));
        owner.read_with(cx, |app, _| {
            assert!(app.page == P::Game(1) && !app.on_store_product(1));
            assert!(app.popup == crate::Popup::None);
            assert!(app.rt.messenger.pending.is_empty());
        });
    }

    #[::core::prelude::v1::test]
    fn ancient_and_future_invites_do_not_start_games() {
        assert!(!fresh(600, 0));
        assert!(fresh(5000, 4400));
        assert!(!fresh(5000, 4399));
        assert!(!fresh(5000, 5031));
    }

    #[::core::prelude::v1::test]
    fn game_invite_uses_only_the_app_attribute() {
        for raw in [
            r#"[gameinvite appid="730" lobby="42"][/gameinvite]"#,
            r#"[gameinvite connect=" appid=23 +connect foo" appid=730][/gameinvite]"#,
            "[invite APPID='730'][/invite]",
            "[\tgameinvite\r\n appid = 730\r\n connect=\"private\"][/gameinvite]",
            "steam://joinlobby/730/42/43",
        ] {
            assert_eq!(
                Invite::parse(raw),
                Some(Invite {
                    app: Some(730),
                    remote: false
                })
            );
            assert_eq!(message_label(raw), "Приглашение в игру · Steam #730");
        }
        for plain in [
            "[invitee] привет",
            "Привет!",
            "steam://joinlobby/1/x",
            "[url]сайт[/url]",
        ] {
            assert_eq!(Invite::parse(plain), None);
            assert_eq!(message_label(plain), plain);
        }
    }

    #[::core::prelude::v1::test]
    fn unknown_and_remote_invites_never_copy_payloads() {
        let remote = r#"[gameinvite appid="1" remoteplay="auth=private"][/gameinvite]"#;
        assert_eq!(
            message_label(remote),
            "Приглашение в Remote Play · Steam #1"
        );
        for raw in [
            r#"[gameinvite appid="4294967296" connect="private"]"#,
            r#"[gameinvite connect="private appid=540"#,
            "[gameinvite appid=0]private[/gameinvite]",
        ] {
            assert_eq!(message_label(raw), "Приглашение в игру");
        }
    }
}
