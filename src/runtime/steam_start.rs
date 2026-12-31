//! A pending launch may outlive the account, installation or agreement that
//! created it. Check them again when the native client has actually signed in.
use super::{library, Launcher};
use crate::{
    install::{play::Settings, Entry},
    model::{Launch, Target},
    native::steam_client::{self, Client, ReadyState, TIMEOUT},
};
use std::{
    path::PathBuf,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct SetupState {
    bootstrapping: bool,
    update: bool,
    probe: Option<Instant>,
}

impl SetupState {
    fn snapshot(app: &Launcher) -> Self {
        Self {
            bootstrapping: app.rt.steam_bootstrapping,
            update: app.rt.steam_update_available,
            probe: app.rt.steam_update_probe,
        }
    }
}

const SUPPRESS_STEAM_OVERLAY: bool = true;

pub(super) enum Selection {
    Ready(Client, Option<String>),
    Setup { updating: bool },
}

pub(super) struct Prepared {
    pub(super) permit: steam_client::LaunchPermit,
    pub(super) result: Result<Selection, &'static str>,
}

impl Prepared {
    // Runs only on the background executor. Even a failed selection belongs
    // to this permit and must be checked against the current request first.
    fn select(
        permit: steam_client::LaunchPermit,
        state: SetupState,
        source: Launch,
        owner: u64,
    ) -> Self {
        let result = (|| {
            let Target::Steam(appid) = source.target else {
                return Err("Для запуска нужна игра Steam.");
            };
            match steam_client::prepare_for_play(&permit, state.bootstrapping, state.update)? {
                steam_client::Preparation::Setup { updating } => Ok(Selection::Setup { updating }),
                steam_client::Preparation::Ready(root) => {
                    let mut client = Client::for_launch(root, owner, appid, SUPPRESS_STEAM_OVERLAY)?;
                    let build = library::installed_build(&source.dir, appid);
                    if let Some(version) = &build {
                        client.set_installed_game(source.dir, version.clone());
                    }
                    Ok(Selection::Ready(client, build))
                }
            }
        })();
        Self { permit, result }
    }
}

// A reconnect may reuse both the account ID and worker slot. Keep the
// original session identity through the queue, setup and native client wait.
#[derive(Clone)]
struct LaunchAccount {
    profile: u64,
    slot: u64,
    owner: u64,
    session: Weak<String>,
}

impl LaunchAccount {
    fn capture(app: &Launcher, slot: u64) -> Option<Self> {
        let account = app.rt.all_steam().find(|p| p.generation == slot)?;
        Some(Self {
            profile: app.rt.profile_key,
            slot,
            owner: account.id?,
            session: Arc::downgrade(account.session.as_ref()?),
        })
    }

    fn current(&self, app: &Launcher, invitation: bool) -> bool {
        let rt = &app.rt;
        !rt.background_games.draining()
            && self.profile == rt.profile_key
            && self.profile == rt.selected_profile_key()
            && (!invitation
                || (rt.steam.generation == self.slot
                    && rt.steam.id == Some(self.profile)
                    && !rt.loading))
            && rt.all_steam().any(|a| {
                a.generation == self.slot
                    && a.id == Some(self.owner)
                    && a.grant_catalog_ready()
                    && a.session
                        .as_ref()
                        .is_some_and(|s| self.session.as_ptr() == Arc::as_ptr(s))
            })
    }
}

/// Bootstrapping can finish after a library refresh or an account switch.
/// Retain the identity of the requested copy, never a transient row number.
#[derive(Clone)]
pub(crate) struct Retry {
    uid: String,
    pub(super) source: Launch,
    account: LaunchAccount,
    settings: Settings,
    pub(super) invite: Option<(u32, u64, Option<dash_cm::Lobby>)>,
}

impl Retry {
    pub(super) fn capture(
        app: &Launcher,
        i: usize,
        source: Launch,
        slot: u64,
        invite: Option<(u32, u64, Option<dash_cm::Lobby>)>,
    ) -> Option<Self> {
        Some(Self {
            uid: app.games.get(i)?.uid.clone(),
            account: LaunchAccount::capture(app, slot)?,
            settings: app.rt.prefs.play_settings(&source.target),
            source,
            invite,
        })
    }

    // Waiting for a different launch or cloud teardown doesn't start the game.
    // Keep Cancel available through both the queue and the disk probe.
    pub(super) fn wait_for_turn(self, app: &mut Launcher, cx: &mut super::Cx) {
        app.rt.launch_serial = app.rt.launch_serial.wrapping_add(1);
        let serial = app.rt.launch_serial;
        app.rt.pending.insert(self.uid.clone(), serial);
        app.rt.starting.insert(self.uid.clone());
        app.begin_couch_splash(&self.uid);
        cx.spawn(async move |weak, cx| {
            let mut permit = steam_client::launch_permit().await;
            let Ok(Some((_, mut state))) = weak.update(cx, |app, cx| self.pending_state(app, serial, cx))
            else {
                return;
            };
            loop {
                let source = self.source.clone();
                let owner = self.account.owner;
                let prepared = cx
                    .background_executor()
                    .spawn(async move { Prepared::select(permit, state, source, owner) })
                    .await;
                let next = weak.update(cx, |app, cx| {
                    self.finish_probe(app, serial, state, prepared, cx)
                });
                let Ok(Some((guard, current))) = next else {
                    return;
                };
                permit = guard;
                state = current;
            }
        })
        .detach();
    }

    fn pending_state(
        &self,
        app: &mut Launcher,
        serial: u64,
        cx: &mut super::Cx,
    ) -> Option<(usize, SetupState)> {
        if app.rt.pending.get(&self.uid) != Some(&serial) || !app.rt.starting.contains(&self.uid) {
            return None;
        }
        if let Some(i) = self.resolve(app) {
            return Some((i, SetupState::snapshot(app)));
        }
        self.take_turn(app, serial);
        if app.rt.profile_key == self.account.profile && app.popup == crate::Popup::None {
            app.notice("Аккаунт, игра или параметры изменились. Повторите запуск.");
        }
        cx.notify();
        None
    }

    fn finish_probe(
        &self,
        app: &mut Launcher,
        serial: u64,
        state: SetupState,
        prepared: Prepared,
        cx: &mut super::Cx,
    ) -> Option<(steam_client::LaunchPermit, SetupState)> {
        let (i, current) = self.pending_state(app, serial, cx)?;
        // A concurrent setup or update probe changed the route. Drop the
        // previous client and repeat under the same permit.
        if state != current {
            return Some((prepared.permit, current));
        }
        if self.take_turn(app, serial) {
            app.execute_source(i, self.invite, Some(prepared), cx);
            cx.notify();
        }
        None
    }

    fn take_turn(&self, app: &mut Launcher, serial: u64) -> bool {
        if app.rt.pending.get(&self.uid) != Some(&serial) {
            return false;
        }
        app.rt.pending.remove(&self.uid);
        app.rt.starting.remove(&self.uid)
    }

    pub(super) fn resolve(&self, app: &Launcher) -> Option<usize> {
        if let Some((id, slot, lobby)) = self.invite {
            if self.source.target != Target::Steam(id)
                || slot != self.account.slot
                || lobby.is_some_and(|l| l.app != id)
                || !app.rt.owners(&self.source.target).contains(&slot)
            {
                return None;
            }
        } else if app.rt.preferred_owner(&self.source.target) != Some(self.account.slot) {
            return None;
        }
        if !self.account.current(app, self.invite.is_some())
            || app.rt.playing.contains(&self.uid)
            || app.rt.prefs.play_settings(&self.source.target) != self.settings
            || !source_current(app, &self.uid, &self.source, self.invite.is_some())
        {
            return None;
        }
        app.games.iter().position(|g| g.uid == self.uid)
    }
}

pub(super) enum LaunchPlan {
    AppId(Client, String, Option<dash_cm::Lobby>),
    Entry(
        Client,
        Entry,
        PathBuf,
        String,
        Option<dash_cm::Lobby>,
        u32,
        bool,
    ),
}

pub(super) struct Start {
    client: Option<Client>,
    steam_root: PathBuf,
    appid: u32,
    account: LaunchAccount,
    preferred: Option<u64>,
    entry: Entry,
    build: Option<String>,
    hidden_requested: bool,
    invitation: bool,
    lobby: Option<dash_cm::Lobby>,
    wait: Wait,
    started_by_dash: bool,
    reuse_only: bool,
    started_on_hidden_desktop: bool,
    suppress_steam_overlay: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    AppId,
    EntryWithClient,
}

// A publisher bootstrapper can disappear before its successor starts. Once
// the game has taken over, an exit should return to Big Picture immediately.
pub(super) const HANDOFF_GRACE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Handoff {
    settled: bool,
}

impl Handoff {
    pub(super) fn observe(
        &mut self,
        successor: bool,
        since_first_process: Duration,
        appid: u32,
        owner: Option<u64>,
        activity: (u32, u32),
    ) {
        self.settled |= successor
            || since_first_process >= HANDOFF_GRACE
            || (activity.0 == appid
                && activity.1 != 0
                && owner.is_some_and(|id| id as u32 == activity.1));
    }

    pub(super) fn waiting(&self, absent: Duration) -> bool {
        !self.settled && absent < HANDOFF_GRACE
    }
}

// When Steam runs on a hidden desktop, never hand off via `-applaunch` or the
// game would spawn on the hidden desktop too. Always launch the game directly
// on the user's desktop with SteamAppId/SteamGameId env vars.
fn route(
    hidden_desktop: bool,
    managed: bool,
    settings: &Settings,
    selected: &Entry,
    default: impl FnOnce() -> Option<Entry>,
) -> Route {
    if !hidden_desktop
        && managed
        && (settings.mode.is_none() || default().as_ref() == Some(selected))
    {
        Route::AppId
    } else {
        Route::EntryWithClient
    }
}

fn source_current(app: &Launcher, uid: &str, source: &Launch, invitation: bool) -> bool {
    let Target::Steam(appid) = source.target else {
        return false;
    };
    let Some(game) = app.games.iter().find(|g| g.uid == uid) else {
        return false;
    };
    if app.game_in_use(game) || app.needs_repair(source) {
        return false;
    }
    let current = if invitation {
        if !app.public_game(game) {
            return false;
        }
        app.steam_invite_source(game, appid)
    } else {
        if !app.visible(game)
            || !game.installed()
            || app.rt.installs.contains(&source.target)
            || app.transfer_for_target(&source.target).is_some()
        {
            return false;
        }
        game.sources.first()
    };
    current.is_some_and(|s| s.target == source.target && s.dir == source.dir)
}

// Updating may consume the entire normal sign-in interval. Its clock
// must not eat the following phase. Flapping signals still have a hard cap.
struct Wait {
    began: Instant,
    phase: Instant,
    updating: bool,
    library_started: bool,
}
impl Wait {
    fn new(now: Instant) -> Self {
        Self {
            began: now,
            phase: now,
            updating: false,
            library_started: false,
        }
    }
    fn observe(&mut self, now: Instant, stage: ReadyState) {
        let updating = stage == ReadyState::Updating;
        // A late successful sign-in still needs time to load the library.
        // Allow this transition once, even if ActiveUser briefly drops out.
        let library = stage == ReadyState::LoadingLibrary;
        if self.updating != updating || (library && !self.library_started) {
            self.phase = now;
            self.updating = updating;
        }
        self.library_started |= library;
    }
    fn check(&self, now: Instant, hidden: bool, owns: bool) -> Result<(), &'static str> {
        let limit = if self.updating {
            900
        } else if hidden {
            100
        } else {
            300
        };
        if now.duration_since(self.phase).as_secs() < limit
            && now.duration_since(self.began).as_secs() < 1200
        {
            return Ok(());
        }
        Err(if self.updating {
            steam_client::UPDATE_DELAYED
        } else if hidden && owns {
            steam_client::LOGIN_DELAYED
        } else {
            TIMEOUT
        })
    }
}

impl Start {
    pub(super) fn prepare(
        app: &Launcher,
        session: u64,
        source: &Launch,
        entry: &Entry,
        client: Client,
        build: Option<String>,
        invite: Option<(u32, u64, Option<dash_cm::Lobby>)>,
    ) -> Result<Self, &'static str> {
        let Target::Steam(appid) = source.target else {
            return Err("Для запуска нужна игра Steam.");
        };
        if app.needs_repair(source) {
            return Err(super::REPAIR_REQUIRED);
        }
        let account = LaunchAccount::capture(app, session)
            .ok_or("Войдите в аккаунт Steam, на котором есть эта игра.")?;
        let use_hidden = client.managed();
        let steam_root = client.root().to_path_buf();
        Ok(Self {
            reuse_only: client.reuse_only(),
            client: Some(client),
            steam_root,
            appid,
            account,
            // A one-shot choice is cleared immediately after preparation.
            preferred: app.rt.update_owner(&source.target),
            entry: entry.clone(),
            build,
            hidden_requested: use_hidden,
            invitation: invite.is_some(),
            lobby: invite.and_then(|v| v.2),
            wait: Wait::new(Instant::now()),
            started_by_dash: false,
            started_on_hidden_desktop: false,
            suppress_steam_overlay: SUPPRESS_STEAM_OVERLAY,
        })
    }

    pub(super) fn steam_root(&self) -> PathBuf {
        self.steam_root.clone()
    }

    pub(super) fn started_by_dash(&self) -> bool {
        !self.reuse_only && self.started_by_dash
    }

    pub(super) fn reuse_only(&self) -> bool {
        self.reuse_only
    }

    pub(super) fn begin_wait(&mut self) {
        self.wait = Wait::new(Instant::now());
    }

    pub(super) fn take_client(&mut self) -> Option<Client> {
        self.client.take()
    }

    pub(super) fn restore_client(&mut self, client: Client) {
        self.reuse_only = client.reuse_only();
        self.started_by_dash = client.started_by_dash();
        self.started_on_hidden_desktop = client.started_on_hidden_desktop();
        self.client = Some(client);
    }

    pub(super) fn mark_waiting(&mut self, stage: ReadyState) {
        self.wait.observe(Instant::now(), stage);
    }

    pub(super) fn check_pre_poll(
        &self,
        app: &Launcher,
        source: &Launch,
    ) -> Result<(), &'static str> {
        self.wait.check(
            Instant::now(),
            self.uses_background_client(),
            self.started_by_dash || self.started_on_hidden_desktop,
        )?;
        if !self.account.current(app, self.invitation)
            || !app.rt.owners(&source.target).contains(&self.account.slot)
            || (!self.invitation && app.rt.accounts.chosen.as_ref().is_some_and(|(target, slot)| {
                *target == source.target && *slot != self.account.slot
            }))
        {
            return Err("Сеанс Steam изменился. Повторите запуск.");
        }
        if app.needs_repair(source) {
            return Err(super::REPAIR_REQUIRED);
        }
        Ok(())
    }

    fn current(&self, app: &Launcher, uid: &str, source: &Launch, settings: &Settings) -> bool {
        source_current(app, uid, source, self.invitation)
            && (self.invitation || app.rt.update_owner(&source.target) == self.preferred)
            && app.rt.prefs.play_settings(&source.target) == *settings
            && app
                .game_entry_for(source, self.account.slot, settings.mode.as_deref())
                .as_ref()
                == Some(&self.entry)
            && source.target == Target::Steam(self.appid)
            && library::installed_build(&source.dir, self.appid) == self.build
    }

    pub(super) fn finish_launch(
        &mut self,
        app: &mut Launcher,
        uid: &str,
        source: &Launch,
        settings: &Settings,
    ) -> Result<LaunchPlan, &'static str> {
        // Ownership and the session may have changed during the worker poll.
        self.check_pre_poll(app, source)?;
        if !self.current(app, uid, source, settings) {
            return Err("Установка или параметры игры изменились. Повторите запуск.");
        }
        if !app.launch_approved(self.appid, &source.dir, self.account.slot) {
            return Err("Условия запуска изменились. Повторите запуск.");
        }
        // On first use Steam can register the library while signing in. Decide
        // only after it is ready, with the selected copy and build revalidated.
        let active_route = self.ready_route(source, settings, || {
            app.game_entry_for(source, self.account.slot, None)
        });
        if active_route == Route::AppId {
            let client = self.client.take().ok_or(TIMEOUT)?;
            Ok(LaunchPlan::AppId(
                client,
                settings.extra.clone(),
                self.lobby,
            ))
        } else {
            Ok(LaunchPlan::Entry(
                self.client.take().ok_or(TIMEOUT)?,
                self.entry.clone(),
                source.dir.clone(),
                settings.extra.clone(),
                self.lobby,
                self.appid,
                self.suppress_steam_overlay,
            ))
        }
    }

    pub(super) fn uses_background_client(&self) -> bool {
        self.hidden_requested || self.started_on_hidden_desktop
    }

    fn ready_route(
        &self,
        source: &Launch,
        settings: &Settings,
        default: impl FnOnce() -> Option<Entry>,
    ) -> Route {
        // A running client handles -applaunch in its own process. It cannot
        // inherit our child-only overlay settings and may show a prompt for
        // extra arguments. Use the same revalidated publisher entry as a
        // background session, still under Client::dispatch's owner checks.
        if self.suppress_steam_overlay || self.reuse_only {
            return Route::EntryWithClient;
        }
        let hidden = self.uses_background_client();
        let managed = !hidden
            && self.build.is_some()
            && library::steam_client_manages(&self.steam_root, &source.dir, self.appid);
        route(hidden, managed, settings, &self.entry, default)
    }
}

#[cfg(test)]
fn pending_start(steam_root: PathBuf, appid: u32, account: LaunchAccount) -> Start {
    Start {
        steam_root,
        appid,
        build: Some("17".into()),
        entry: Entry::default(),
        hidden_requested: false,
        started_on_hidden_desktop: false,
        client: None,
        account,
        preferred: None,
        invitation: false,
        lobby: None,
        wait: Wait::new(Instant::now()),
        started_by_dash: false,
        reuse_only: false,
        suppress_steam_overlay: false,
    }
}

#[cfg(test)]
#[gpui::test]
fn steam_native_wait_rechecks_the_original_session_and_grant(cx: &mut gpui::TestAppContext) {
    use gpui::prelude::*;
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, _| {
        let worker = a.rt.steam.test_update_catalog(42, 52);
        a.rt.profile_key = a.rt.selected_profile_key();
        a.rt.loading = false;
        let source = Launch {
            target: Target::Steam(42),
            dir: r"D:\Steam\game".into(),
            bytes: 42,
        };
        let account = LaunchAccount::capture(a, 55).unwrap();
        let mut start = pending_start(PathBuf::new(), 42, account);
        assert!(start.check_pre_poll(a, &source).is_ok());
        let original = a.rt.steam.session.replace(Arc::new("replacement".into()));
        assert!(start.check_pre_poll(a, &source).is_err());
        a.rt.steam.session = original;
        a.rt.accounts.chosen = Some((Target::Steam(42), 56));
        assert!(start.check_pre_poll(a, &source).is_err());
        a.rt.accounts.chosen = None;
        assert!(start.check_pre_poll(a, &source).is_ok());
        start.invitation = true;
        assert!(start.check_pre_poll(a, &source).is_ok());
        a.rt.loading = true;
        assert!(start.check_pre_poll(a, &source).is_err());
        a.rt.loading = false;
        drop(worker);
        assert!(start.check_pre_poll(a, &source).is_err());
    });
}

#[test]
fn steam_first_launch_uses_the_library_registered_during_sign_in() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Steam");
    let library = temp.path().join("Games");
    let source = Launch {
        target: Target::Steam(1422450),
        dir: library.join("steamapps/common/Deadlock"),
        bytes: 42,
    };
    let mut start = pending_start(root.clone(), 1422450, LaunchAccount {
        owner: 1,
        slot: 2,
        profile: 3,
        session: Weak::new(),
    });
    let resolve = |start: &Start| start.ready_route(&source, &Settings::default(), || None);
    assert_eq!(resolve(&start), Route::EntryWithClient);
    std::fs::create_dir_all(root.join("steamapps")).unwrap();
    let library = library.to_string_lossy().replace('\\', "\\\\");
    std::fs::write(
        root.join("steamapps/libraryfolders.vdf"),
        format!(
            r#""libraryfolders"
{{
    "1"
    {{
        "path" "{library}"
        "apps"
        {{
            "1422450" "42"
        }}
    }}
}}"#
        ),
    )
    .unwrap();
    assert_eq!(resolve(&start), Route::AppId);
    start.reuse_only = true;
    assert_eq!(resolve(&start), Route::EntryWithClient);
    start.reuse_only = false;
    assert!(!start.uses_background_client());
    start.suppress_steam_overlay = true;
    assert_eq!(resolve(&start), Route::EntryWithClient);
    assert_eq!(
        start.ready_route(
            &source,
            &Settings { extra: "-fullscreen".into(), ..Settings::default() },
            || panic!("DASH must not send custom settings to the running client's relay"),
        ),
        Route::EntryWithClient
    );
    start.suppress_steam_overlay = false;
    start.hidden_requested = true;
    assert!(start.uses_background_client());
    assert_eq!(resolve(&start), Route::EntryWithClient);
    start.hidden_requested = false;
    start.started_on_hidden_desktop = true;
    assert!(start.uses_background_client());
    assert_eq!(resolve(&start), Route::EntryWithClient);
    start.started_on_hidden_desktop = false;
    start.build = None;
    assert_eq!(resolve(&start), Route::EntryWithClient);
    start.started_by_dash = true;
    assert!(start.started_by_dash());
    start.reuse_only = true;
    assert!(start.reuse_only());
    assert!(!start.started_by_dash());
}

#[test]
fn steam_splash_gap_is_short_and_does_not_delay_a_confirmed_exit() {
    let mut handoff = Handoff::default();
    let observe = |h: &mut Handoff, successor, seconds, activity| {
        h.observe(
            successor,
            Duration::from_secs(seconds),
            42,
            Some(77),
            activity,
        );
    };
    observe(&mut handoff, false, 0, (42, 99));
    observe(&mut handoff, false, 2, (99, 77));
    assert!(handoff.waiting(Duration::from_secs(6)));
    assert!(!handoff.waiting(Duration::from_secs(10)));
    observe(&mut handoff, false, 3, (42, 77));
    observe(&mut handoff, false, 4, (0, 0));
    assert!(!handoff.waiting(Duration::ZERO));
    for (successor, seconds) in [(true, 2), (false, 10)] {
        let mut h = Handoff::default();
        observe(&mut h, successor, seconds, (0, 0));
        assert!(!h.waiting(Duration::ZERO));
    }
}

#[test]
fn steam_default_handoff_preserves_local_copies_and_hidden_desktop() {
    let standard = |hidden, managed| {
        route(
            hidden,
            managed,
            &Settings::default(),
            &Entry::default(),
            || panic!("the default entry was already resolved"),
        )
    };
    assert_eq!(standard(false, true), Route::AppId);
    assert_eq!(standard(false, false), Route::EntryWithClient);
    assert_eq!(standard(true, true), Route::EntryWithClient);
    assert_eq!(standard(true, false), Route::EntryWithClient);
    let alt = Settings {
        mode: Some("alternate".into()),
        ..Settings::default()
    };
    let selected = Entry {
        exe: "alt.exe".into(),
        ..Entry::default()
    };
    assert_eq!(
        route(false, true, &alt, &selected, || Some(Entry::default())),
        Route::EntryWithClient
    );
    assert_eq!(
        route(true, true, &alt, &selected, || Some(Entry::default())),
        Route::EntryWithClient
    );
}

#[test]
fn steam_explicit_default_handoff_rechecks_the_whole_publisher_entry() {
    let selected = Entry {
        exe: "Warhammer 40000 Space Marine 2.exe".into(),
        args: r"--cwd client_pc\root\bin\pc".into(),
        working: r"client_pc\root\bin\pc".into(),
    };
    let settings = Settings {
        mode: Some("selected-row".into()),
        ..Settings::default()
    };
    let resolve = |managed, current| route(false, managed, &settings, &selected, || current);
    assert_eq!(resolve(true, Some(selected.clone())), Route::AppId);
    assert_eq!(
        resolve(false, Some(selected.clone())),
        Route::EntryWithClient
    );
    assert_eq!(resolve(true, None), Route::EntryWithClient);
    for changed in [
        Entry {
            args: "-dx12".into(),
            ..selected.clone()
        },
        Entry {
            working: "other".into(),
            ..selected.clone()
        },
        Entry {
            exe: "other.exe".into(),
            ..selected.clone()
        },
    ] {
        assert_eq!(resolve(true, Some(changed)), Route::EntryWithClient);
    }
}

#[cfg(test)]
#[gpui::test]
fn steam_pending_invitation_rechecks_privacy_and_selected_copy(cx: &mut gpui::TestAppContext) {
    use gpui::prelude::*;
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, _| {
        let i = a.index("cyberpunk");
        let game = &mut a.games[i];
        game.steam = 7;
        game.owned = true;
        let source = Launch {
            target: Target::Steam(7),
            dir: r"D:\Steam\game".into(),
            bytes: 42,
        };
        game.sources = vec![source.clone()];
        game.drive = 'D';
        let uid = game.uid.clone();
        assert!(source_current(a, &uid, &source, true));
        assert!(source_current(a, &uid, &source, false));
        a.rt.repair
            .insert((source.target.clone(), source.dir.clone()));
        assert!(!source_current(a, &uid, &source, true));
        assert!(!source_current(a, &uid, &source, false));
        a.rt.repair.clear();
        a.rt.steam_game = 7;
        assert!(!source_current(a, &uid, &source, false));
        a.rt.steam_game = 0;
        a.rt.prefs.private.insert(uid.clone());
        assert!(!source_current(a, &uid, &source, true));
        a.rt.prefs.private.remove(&uid);
        // The previous copy remains in the list, but is no longer the invited one.
        a.games[i].sources.insert(
            0,
            Launch {
                dir: r"C:\Steam\game".into(),
                ..source.clone()
            },
        );
        assert!(!source_current(a, &uid, &source, true));
    });
}

#[cfg(test)]
#[gpui::test]
fn steam_queued_turn_cannot_claim_a_cancelled_or_newer_launch(cx: &mut gpui::TestAppContext) {
    use gpui::prelude::*;
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, _| {
        let _session = a.rt.steam.test_update_catalog(42, 52);
        let i = a.index("cyberpunk");
        let source = Launch {
            target: Target::Steam(42),
            dir: r"D:\Steam\game".into(),
            bytes: 42,
        };
        let request = Retry::capture(a, i, source, 55, None).unwrap();
        let uid = request.uid.clone();
        assert!(!request.take_turn(a, 1));
        a.rt.pending.insert(uid.clone(), 2);
        a.rt.starting.insert(uid.clone());
        assert!(!request.take_turn(a, 1));
        assert!(a.rt.starting.contains(&uid));
        assert!(request.take_turn(a, 2));
        assert!(!request.take_turn(a, 2));
        assert!(!a.rt.starting.contains(&uid));
        assert!(!a.rt.pending.contains_key(&uid));
        assert!(!a.rt.playing.contains(&uid));
    });
}

#[cfg(test)]
#[gpui::test]
fn steam_background_preparation_rechecks_state_and_approval(cx: &mut gpui::TestAppContext) {
    use gpui::prelude::*;
    // Independent of the native process manager and other launch tests.
    static GATE: std::sync::OnceLock<futures_util::lock::Mutex<()>> = std::sync::OnceLock::new();
    let gate = GATE.get_or_init(|| futures_util::lock::Mutex::new(()));
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let _session = a.rt.steam.test_update_catalog(42, 52);
        a.rt.profile_key = a.rt.selected_profile_key();
        a.rt.loading = false;
        a.popup = crate::Popup::None;
        let i = a.index("cyberpunk");
        let source = Launch {
            target: Target::Steam(42),
            dir: r"D:\Steam\game".into(),
            bytes: 42,
        };
        let game = &mut a.games[i];
        game.owned = true;
        game.steam = 42;
        game.sources = vec![source.clone()];
        game.drive = 'D';
        let request = Retry::capture(a, i, source, 55, None).unwrap();
        let uid = request.uid.clone();
        a.rt.pending.insert(uid.clone(), 7);
        a.rt.starting.insert(uid.clone());
        let (_, before) = request.pending_state(a, 7, cx).unwrap();
        let mut permit = gate.try_lock().unwrap();
        let mut state = before;
        for step in 0..3 {
            match step {
                0 => a.rt.steam_bootstrapping = !a.rt.steam_bootstrapping,
                1 => a.rt.steam_update_available = !a.rt.steam_update_available,
                _ => a.rt.steam_update_probe = Some(Instant::now()),
            }
            let stale = Prepared {
                permit,
                result: Err("stale worker error"),
            };
            (permit, state) = request.finish_probe(a, 7, state, stale, cx).unwrap();
            assert!(gate.try_lock().is_none());
            assert!(a.popup == crate::Popup::None);
            assert_eq!(a.rt.pending[&uid], 7);
        }
        // No approval was granted in this synthetic session. The old setup
        // must not open another EULA or start a package job.
        a.rt.steam_bootstrapping = false;
        let setup = Prepared {
            permit,
            result: Ok(Selection::Setup { updating: false }),
        };
        let state = SetupState::snapshot(a);
        assert!(request.finish_probe(a, 7, state, setup, cx).is_none());
        assert!(a.agreement.is_none() && !a.rt.steam_bootstrapping);
        assert!(a.rt.steam_setup_retry.is_none() && a.rt.status.contains("Условия"));
        assert!(!a.rt.starting.contains(&uid) && !a.rt.pending.contains_key(&uid));
        assert!(gate.try_lock().is_some());

        a.popup = crate::Popup::None;
        a.rt.pending.insert(uid.clone(), 8);
        a.rt.starting.insert(uid.clone());
        let old = Prepared {
            permit: gate.try_lock().unwrap(),
            result: Err("cancelled worker error"),
        };
        assert!(request.finish_probe(a, 7, state, old, cx).is_none());
        assert!(a.popup == crate::Popup::None && a.rt.starting.contains(&uid));
        assert_eq!(a.rt.pending[&uid], 8);
    });
}

#[cfg(test)]
#[gpui::test]
fn setup_retry_follows_the_owned_copy_and_stops_on_repair_or_owner_change(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::prelude::*;
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        let _session = a.rt.steam.test_update_catalog(42, 52);
        a.rt.profile_key = a.rt.selected_profile_key();
        let i = a.index("cyberpunk");
        let other = (i + 1) % a.games.len();
        let source = Launch {
            target: Target::Steam(42),
            dir: r"D:\Steam\game".into(),
            bytes: 42,
        };
        let game = &mut a.games[i];
        game.owned = true;
        game.steam = 42;
        game.sources = vec![source.clone()];
        game.drive = 'D';
        let retry = Retry::capture(a, i, source.clone(), 55, None).unwrap();
        assert_eq!(retry.resolve(a), Some(i));
        let mut changed = retry.clone();
        changed.settings.extra.push_str("different");
        assert_eq!(changed.resolve(a), None);
        changed = retry.clone();
        changed.invite = Some((43, 55, None));
        assert_eq!(changed.resolve(a), None);
        changed.invite = Some((42, 56, None));
        assert_eq!(changed.resolve(a), None);
        a.rt.playing.insert(retry.uid.clone());
        assert_eq!(retry.resolve(a), None);
        a.rt.playing.remove(&retry.uid);
        a.games.swap(i, other);
        assert_eq!(retry.resolve(a), Some(other));
        a.rt.repair
            .insert((source.target.clone(), source.dir.clone()));
        assert_eq!(retry.resolve(a), None);
        a.rt.repair.clear();
        a.games[other].sources[0].dir = r"C:\Other".into();
        assert_eq!(retry.resolve(a), None);
        a.games[other].sources[0] = source;
        assert_eq!(retry.resolve(a), Some(other));
        let session = a.rt.steam.session.take();
        assert_eq!(retry.resolve(a), None);
        a.rt.steam.session = Some(Arc::new("replacement fixture".into()));
        assert_eq!(retry.resolve(a), None);
        a.rt.steam.session = session;
        let mut second = crate::accounts::Steam::default();
        let _other_session = second.test_update_catalog(42, 52);
        second.generation = 56;
        second.id = Some(a.rt.steam.id.unwrap() + 1);
        a.rt.accounts.steam.push(second);
        a.rt.accounts.invalidate_owners();
        a.rt.accounts.chosen = Some((Target::Steam(42), 55));
        assert_eq!(retry.resolve(a), Some(other));
        a.rt.steam_setup_retry = Retry::capture(a, other, retry.source.clone(), 55, None);
        a.popup = crate::Popup::None;
        a.finish_steam_bootstrap(Ok(()), cx);
        assert!(a.popup == crate::Popup::None && a.rt.steam_setup_retry.is_none());
        assert!(a.rt.starting.is_empty());
        a.rt.steam.generation = 57;
        assert_eq!(retry.resolve(a), None);
        a.rt.steam.generation = 55;
        a.rt.accounts.chosen = Some((Target::Steam(42), 56));
        assert_eq!(retry.resolve(a), None);
        a.rt.steam_setup_retry = Some(retry);
        a.popup = crate::Popup::SteamSetup;
        a.finish_steam_bootstrap(Ok(()), cx);
        assert!(a.popup == crate::Popup::Notice && a.rt.status.contains("Аккаунт"));
        assert!(a.rt.steam_setup_retry.is_none() && a.rt.starting.is_empty());
    });
}

#[cfg(test)]
#[gpui::test]
fn steam_setup_reports_background_failure_once_after_another_dialog(cx: &mut gpui::TestAppContext) {
    use crate::Popup;
    use gpui::prelude::*;
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        a.rt.steam_bootstrapping = true;
        a.popup = Popup::None;
        a.rt.steam_update_available = true;
        a.rt.steam_update_probe = None;
        a.finish_steam_bootstrap(Err("first failure"), cx);
        assert!(!a.rt.steam_update_available && a.rt.steam_update_probe.is_some());
        assert!(a.popup == Popup::Notice && a.rt.status == "first failure");
        assert!(!a.rt.steam_bootstrapping);
        a.finish_steam_bootstrap(Err("second failure"), cx);
        assert!(a.popup == Popup::Notice && a.rt.status == "first failure");
        assert!(a.rt.steam_setup_notice.is_some());
    });
    app.update(cx, |a, cx| {
        a.popup = Popup::None;
        cx.notify();
    });
    cx.run_until_parked();
    app.update(cx, |a, cx| {
        assert!(a.popup == Popup::Notice && a.rt.status == "second failure");
        assert!(a.rt.steam_setup_notice.is_none());
        a.popup = Popup::None;
        a.finish_steam_bootstrap(Ok(()), cx);
        assert!(a.popup == Popup::None);
    });
}

#[cfg(test)]
#[gpui::test]
fn steam_setup_manual_check_supersedes_a_deferred_error(cx: &mut gpui::TestAppContext) {
    use crate::{studio::Cmd, Popup};
    use gpui::prelude::*;
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
    app.update(cx, |a, cx| {
        a.popup = Popup::Account;
        a.finish_steam_bootstrap(Err("previous failure"), cx);
        assert!(a.rt.steam_setup_notice.is_some());
        a.command(Cmd::InstallSteamRuntime, cx);
        assert!(a.rt.steam_setup_notice.is_none());
        assert!(a.rt.steam_setup_retry.is_none());
        assert!(a.popup == Popup::SteamSetup && a.rt.steam_setup_label.contains("Проверяем"));
    });
}

#[test]
fn late_login_allows_library_loading_once_within_launch_deadline() {
    let now = Instant::now();
    let at = |s| now + Duration::from_secs(s);
    let mut wait = Wait::new(now);
    wait.observe(at(95), ReadyState::LoadingLibrary);
    assert_eq!(wait.check(at(126), true, true), Ok(()));
    wait.observe(at(140), ReadyState::LoadingLibrary);
    wait.observe(at(170), ReadyState::Waiting);
    wait.observe(at(180), ReadyState::LoadingLibrary);
    assert_eq!(
        wait.check(at(195), true, true),
        Err(steam_client::LOGIN_DELAYED)
    );

    let mut capped = Wait::new(now);
    capped.observe(at(1190), ReadyState::LoadingLibrary);
    assert!(capped.check(at(1200), true, true).is_err());
}

#[test]
fn steam_update_and_restart_give_login_its_own_deadline() {
    let now = Instant::now();
    let at = |s| now + Duration::from_secs(s);
    let mut wait = Wait::new(now);
    wait.observe(at(8), ReadyState::Updating);
    wait.observe(at(110), ReadyState::Updating);
    assert_eq!(wait.check(at(239), true, true), Ok(()));
    wait.observe(at(240), ReadyState::Waiting);
    assert_eq!(wait.check(at(266), true, true), Ok(()));
    wait.observe(at(332), ReadyState::Waiting);
    assert_eq!(
        wait.check(at(340), true, true),
        Err(steam_client::LOGIN_DELAYED)
    );
    assert_eq!(wait.check(at(340), true, false), Err(TIMEOUT));
    assert_eq!(wait.check(at(340), false, true), Ok(()));
    wait.observe(at(350), ReadyState::Updating);
    wait.observe(at(1190), ReadyState::Waiting);
    assert!(wait.check(at(1201), true, true).is_err());
    let mut stuck = Wait::new(now);
    stuck.observe(at(1), ReadyState::Updating);
    stuck.observe(at(295), ReadyState::Updating);
    assert_eq!(stuck.check(at(302), true, true), Ok(()));
    assert_eq!(
        stuck.check(at(902), true, true),
        Err(steam_client::UPDATE_DELAYED)
    );
}
