//! A transient GPUI window above a borderless/windowed game. No renderer hooks.
use super::*;
pub(crate) use hotkey::is_dedicated_game_dir;
pub use hotkey::Shortcut;
use hotkey::{Candidate, Signal, Surface};
use library::downloads::Phase;
use std::time::Duration;

mod album;
mod alerts;
mod calls;
mod chat;
mod clock;
mod controller;
mod friends;
mod hotkey;
mod layout;
mod reading;
mod switching;
mod workspace;

#[derive(Default)]
pub(crate) struct State {
    updates: Option<async_channel::Sender<hotkey::Watch>>,
    events: Option<async_channel::Sender<(u64, hotkey::Signal)>>,
    quick_shot: album::QuickShot,
    switching: switching::Windows,
    watch: hotkey::Watch,
    gap: Vec<Candidate>,
    error: Option<SharedString>,
    times: Vec<clock::GameTime>,
    bound: std::sync::Weak<hotkey::Bound>,
    alerts: alerts::Alerts,
    saved_workspace: Option<(Session, workspace::SavedLayout)>,
}

impl State {
    pub(crate) fn status(&self) -> SharedString {
        if self.updates.as_ref().is_some_and(|tx| tx.is_closed()) {
            return "Сочетание клавиш недоступно. Перезапустите DASH.".into();
        }
        self.error
            .clone()
            .unwrap_or_else(|| "Доступен в активном окне игры, в том числе без рамки.".into())
    }

    fn configure(&mut self, games: Vec<Candidate>, shortcut: Shortcut) {
        let Some(tx) = &self.updates else { return };
        if self.watch.shortcut == shortcut && self.watch.games == games {
            return;
        }
        self.watch = hotkey::Watch {
            generation: self.watch.generation.wrapping_add(1),
            games,
            shortcut,
        };
        self.error = None;
        self.bound = Default::default();
        self.quick_shot = Default::default();
        self.alerts.dismiss();
        // The worker needs only the latest snapshot, even during rapid changes.
        let _ = tx.force_send(self.watch.clone());
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Session {
    profile: u64,
    uid: String,
    store: Store,
}

const PANEL_TITLE: &str = "DASH — Игровой оверлей";

impl Session {
    fn panel_title(&self, app: &Launcher) -> String {
        let Some(game) = self
            .game(app)
            .map(|i| &app.games[i])
            .filter(|g| app.public_game(g))
        else {
            return PANEL_TITLE.into();
        };
        let title = game.title.replace(['\0', '\n', '\r'], " ");
        if title.trim().is_empty() {
            PANEL_TITLE.into()
        } else {
            format!("{PANEL_TITLE} · {}", title.trim())
        }
    }

    fn game(&self, app: &Launcher) -> Option<usize> {
        if app.rt.prefs.disable_overlay {
            return None;
        }
        self.running_game(app)
    }

    fn running_game(&self, app: &Launcher) -> Option<usize> {
        if self.profile != app.rt.profile_key {
            return None;
        }
        app.games.iter().position(|g| {
            g.uid == self.uid && (app.demo
                || g.sources.iter().any(|source| {
                    source.target.store() == self.store
                        && app.playing_source(g, source)
                        && app.window_candidate(g, source).is_some()
                })
                || app.overlay_continues(self, g))
        })
    }
}

pub(crate) fn overlay_window(cx: &App) -> Option<WindowHandle<Panel>> {
    cx.windows().into_iter().find_map(|h| h.downcast::<Panel>())
}

/// Activate a second DASH window after GPUI releases its borrow of the first one.
/// Don't synthesize keyboard input or take focus back from a different application.
pub(crate) fn activate_dash_window(window: &Window, cx: &mut App) {
    if let (Some(source), Some(target)) = (Surface::dash_foreground(), Surface::of(window)) {
        if source != target {
            cx.spawn(async move |_| {
                target.activate_from(source);
            })
            .detach();
        }
    }
}

impl Launcher {
    pub(crate) fn voice_game_instance(&self, uid: &str) -> Option<Instant> {
        self.rt.overlay.watch.games.iter().find_map(|candidate| {
            let session = &candidate.session;
            if session.uid != uid || session.running_game(self).is_none() {
                return None;
            }
            clock::instance(self, session)
        })
    }

    pub(crate) fn clear_overlay_gap(&mut self) {
        self.rt.overlay.gap.clear();
    }

    pub(crate) fn overlay_waiting_for_external(&self) -> bool {
        self.rt
            .overlay
            .gap
            .iter()
            .any(|g| g.session.store != Store::Steam)
    }

    // Before publishing a new process sample, give *already watched* external
    // windows one missing sample. Never infer ownership, playtime, install locks
    // or permission to publish screenshots from this overlay-only grace period.
    pub(crate) fn note_overlay_sample(
        &mut self,
        steam: u32,
        client_user: u32,
        detected: Option<&native::activity_index::Active>,
    ) {
        self.clear_overlay_gap();
        if self.rt.loading || self.rt.prefs.disable_overlay {
            return;
        }
        let lost_steam = steam == 0
            && self.rt.own_steam_activity()
            && (client_user == 0 || self.rt.steam.id.is_some_and(|id| id as u32 == client_user));
        let rt = &self.rt;
        if !lost_steam && rt.external_games.is_empty() {
            return;
        }
        let mut gap = Vec::new();
        for previous in &rt.overlay.watch.games {
            let session = &previous.session;
            if session.profile != rt.profile_key || rt.playing.contains(&session.uid) {
                continue;
            }
            let missing = match session.store {
                Store::Steam => {
                    lost_steam
                        && self
                            .games
                            .iter()
                            .any(|g| g.uid == session.uid && g.steam == rt.steam_game)
                }
                Store::Epic | Store::Local => {
                    rt.external_games.iter().any(|s| s.uid == session.uid && s.target.store() == session.store)
                        && detected.is_some_and(|next| !next.iter().any(|s| s.uid == session.uid))
                        && !self.games.iter().any(|g| g.uid == session.uid && g.steam != 0 && g.steam == steam)
                }
            };
            if missing && clock::instance(self, session).is_some() {
                gap.push(previous.clone());
            }
        }
        self.rt.overlay.gap = gap;
    }

    fn overlay_continues(&self, session: &Session, game: &Game) -> bool {
        !self.rt.prefs.disable_overlay
            && self.rt.overlay.gap.iter().any(|old| {
                old.session == *session
                    && clock::instance(self, session).is_some()
                    && game
                        .sources
                        .iter()
                        .any(|s| self.window_candidate(game, s).as_ref() == Some(old))
            })
    }

    fn overlay_games(&self) -> Vec<Candidate> {
        if self.rt.prefs.disable_overlay {
            return Vec::new();
        }
        self.window_candidates()
    }

    fn window_candidate(&self, game: &Game, source: &Launch) -> Option<Candidate> {
        if crate::library::discovery::xbox_launcher(&source.target) {
            return None;
        }
        let mut candidate = Candidate::new(self.rt.profile_key, game, source)?;
        // Don't admit another process in a shared folder as the owner of the
        // overlay. A DASH-started bootstrapper can still hand off to a child.
        let executable = match &source.target {
            Target::File(path) if !self.rt.launched_source(game, source) => Some(path),
            Target::Xbox(_) => Some(self.rt.xbox_executables.get(&source.target)?),
            _ => None,
        };
        if let Some(exe) = executable {
            candidate.bind_executable(exe)?;
        }
        Some(candidate)
    }

    fn window_candidates(&self) -> Vec<Candidate> {
        if self.rt.loading
            || (self.rt.playing.is_empty()
                && self.rt.steam_game == 0
                && self.rt.external_games.is_empty()
                && self.rt.overlay.gap.is_empty())
        {
            return Vec::new();
        }
        let mut games = Vec::new();
        for game in &self.games {
            let live = self.is_playing(game);
            if !live
                && !self
                    .rt
                    .overlay
                    .gap
                    .iter()
                    .any(|old| old.session.uid == game.uid)
            {
                continue;
            }
            for source in &game.sources {
                if let Some(candidate) = self.window_candidate(game, source) {
                    if (live && self.playing_source(game, source))
                        || (self.rt.overlay.gap.contains(&candidate)
                            && clock::instance(self, &candidate.session).is_some())
                    {
                        games.push(candidate);
                    }
                }
            }
        }
        games
    }

    pub(crate) fn refresh_overlay_shortcut(&mut self) {
        let games = self.overlay_games();
        if self.rt.prefs.disable_overlay {
            self.rt.overlay.times.clear();
        }
        self.rt
            .overlay
            .configure(games, self.rt.prefs.overlay_shortcut);
    }

    fn current_overlay_watch(&self, generation: u64) -> bool {
        let watch = &self.rt.overlay.watch;
        !self.rt.prefs.disable_overlay
            && !self.rt.loading
            && watch.generation == generation
            && watch.shortcut == self.rt.prefs.overlay_shortcut
            && watch
                .games
                .first()
                .is_some_and(|g| g.session.profile == self.rt.profile_key)
    }

    pub(crate) fn watch_overlay(cx: &mut Cx) {
        if cfg!(any(test, feature = "previews")) {
            return;
        }
        let (send, updates) = async_channel::bounded(1);
        let (events, receive) = async_channel::bounded(4);
        let request_events = events.clone();
        let worker = std::thread::Builder::new()
            .name("dash-overlay".into())
            .spawn(move || hotkey::watch(updates, events));
        if worker.is_err() {
            native::log("overlay shortcut worker unavailable");
        }
        cx.spawn(async move |owner, cx| {
            if owner
                .update(cx, |app, _| {
                    app.rt.overlay.updates = Some(send);
                    app.rt.overlay.events = Some(request_events);
                })
                .is_err()
            {
                return;
            }
            while let Ok(window) = owner.update(cx, |app, cx| {
                let mut games = app.window_candidates();
                app.reconcile_game_windows(&games, cx);
                if app.rt.prefs.disable_overlay {
                    games.clear();
                }
                clock::tick(app, &games, cx);
                app.rt
                    .overlay
                    .configure(games, app.rt.prefs.overlay_shortcut);
                app.prune_overlay_alerts(cx);
                overlay_window(cx)
            }) {
                if let Some(window) = window {
                    let surfaces = window.update(cx, |panel, window, cx| {
                        let app = panel.owner.read(cx);
                        let surface = Surface::of(window);
                        if !panel.game.visible()
                            || panel.session.game(app).is_none()
                            || !clock::attached(app, &panel.session, panel.game)
                            || !surface.is_some_and(Surface::visible_foreground)
                        {
                            panel.workspace.cancel_exit();
                            panel.save_workspace(cx);
                            panel.close_album(window, cx);
                            window.remove_window();
                            None
                        } else {
                            panel.invalidate_people();
                            cx.notify();
                            Some((panel.game, surface?))
                        }
                    });
                    // SetWindowPos may dispatch WM_SIZE synchronously. Release
                    // the GPUI borrow before following a game or DPI change.
                    if let Ok(Some((game, panel))) = surfaces {
                        game.align_panel(panel);
                    }
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
        cx.spawn(async move |owner, cx| {
            while let Ok((generation, signal)) = receive.recv().await {
                let Some(launcher) = owner.upgrade() else { break };
                let Some(shortcut) = launcher.read_with(cx, |app, _| {
                    app.current_overlay_watch(generation).then_some(app.rt.prefs.overlay_shortcut)
                }) else { continue };
                let error: Option<SharedString> = match signal {
                    Signal::Bound(active) => {
                        let _ = owner.update(cx, |app, _| {
                            if let Some(binding) = active.upgrade() {
                                app.track_game_surface(&binding);
                            }
                            app.rt.overlay.bound = active;
                        });
                        continue;
                    }
                    Signal::Capture(binding) => {
                        let _ = owner.update(cx, |app, cx| app.capture_bound_frame(&binding, cx));
                        continue;
                    }
                    Signal::Conflict(true) => Some(format!(
                        "{} занято. Выберите другое сочетание или освободите его в другой программе.",
                        shortcut.label()
                    ).into()),
                    Signal::Conflict(false) => None,
                    Signal::Show(binding, pressed) => {
                        let Some((session, game)) = binding.upgrade().map(|b| (b.session.clone(), b.game)) else {
                            continue;
                        };
                        if !game.visible_foreground() || launcher.read_with(cx, |app, cx|
                            session.game(app).is_none() || overlay_window(cx).is_some()) {
                            continue;
                        }
                        let destination = launcher.read_with(cx, |app, cx|
                            app.overlay_destination(&binding, pressed, cx));
                        let Some(options) = game.options() else { continue };
                        let opened = cx.open_window(options, move |window, cx| {
                            cx.new(|cx| Panel::new(launcher, session, game, window, cx))
                        }).await;
                        if let Ok(handle) = opened {
                            let panel = handle.update(cx, |panel, window, cx| {
                                let app = panel.owner.read(cx);
                                if !app.current_overlay_watch(generation)
                                    || panel.session.game(app).is_none()
                                    || !hotkey::Bound::current(&binding, &app.rt.overlay.bound)
                                    || !game.verified_window(&panel.session, &app.rt.overlay.watch.games) {
                                    return None;
                                }
                                Surface::of(window)
                            }).ok().flatten();
                            if panel.is_some_and(|p| game.present_panel(p)) {
                                let _ = handle.update(cx, |panel, window, cx| {
                                    // GPUI can publish activation one frame after Win32.
                                    let ready = move |panel: &mut Panel, window: &mut Window, cx: &mut Context<Panel>| {
                                        panel.restore_workspace(window, cx);
                                        if let Some(destination) = destination {
                                            destination.follow(panel, window, cx);
                                        }
                                    };
                                    if window.is_window_active() {
                                        ready(panel, window, cx);
                                    } else {
                                        cx.on_next_frame(window, ready);
                                        cx.notify();
                                    }
                                });
                                None
                            } else {
                                let _ = handle.update(cx, |_, window, _| window.remove_window());
                                Some("Окно игры не передало фокус. Попробуйте оконный режим без рамки.".into())
                            }
                        } else {
                            Some("Не удалось открыть окно оверлея. Попробуйте ещё раз.".into())
                        }
                    }
                };
                let _ = owner.update(cx, |app, cx| {
                    if app.current_overlay_watch(generation) && app.rt.overlay.error != error {
                        app.rt.overlay.error = error;
                        cx.notify();
                    }
                });
            }
            let _ = owner.update(cx, |app, cx| {
                app.rt.overlay.bound = Default::default();
                app.rt.overlay.alerts.dismiss();
                cx.notify();
            });
        }).detach();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Friends,
    Awards,
    Notes,
    Downloads,
    Time,
}
const TABS: [(Tab, &str); 5] = [
    (Tab::Friends, "Друзья"),
    (Tab::Awards, "Достижения"),
    (Tab::Notes, "Заметки"),
    (Tab::Downloads, "Загрузки"),
    (Tab::Time, "Время"),
];

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum AwardFilter {
    #[default]
    All,
    Locked,
    Earned,
}

#[derive(Clone)]
enum Intent {
    Resume,
    ExitGame,
    ConfirmExit(Instant),
    CancelExit,
    ToggleWin(workspace::Win),
    OpenWin(workspace::Win),
    CloseWin(workspace::Win),
    FocusWin(workspace::Win),
    Album(u64, album::Command),
    Clock(clock::Command),
    Tab(Tab),
    FriendsInGame(bool),
    FriendsUnread(bool),
    ClearFriendQuery,
    Awards(layout::awards::Command),
    Chat(chat::Target),
    Dialog(u64, chat::Command),
    Profile(chat::Target),
    Game,
    Friends,
    Downloads,
    Transfer(crate::runtime::TransferKey, Phase),
    Guide(reading::Command),
    Community,
    SaveNote,
    CancelDelete,
    CopyNote(String),
    DeleteNote(usize, String),
}

pub(crate) struct Panel {
    pub(crate) owner: Entity<Launcher>,
    session: Session,
    game: Surface,
    focus: FocusHandle,
    tab: Tab,
    friends: friends::Directory,
    achievements: layout::awards::Browser,
    notes: Notes,
    reading: reading::Browser,
    chat: chat::Chat,
    album: album::Album,
    workspace: workspace::Workspace,
    pad: controller::Pad,
}

// Start only the local overrides that the opening layout can show. A hidden
// About window should not cause the poster and icon to be decoded behind it.
fn opening_art(
    game: &Game,
    workspace: &workspace::Workspace,
) -> [Option<(&'static str, art::Kind)>; 4] {
    use art::Kind::*;
    let poster = !workspace.active || workspace.is_open(workspace::Win::About);
    [
        (poster, Cover),
        (poster, Hero),
        (workspace.active, Logo),
        (poster, AppIcon(game.steam)),
    ]
    .map(|(visible, kind)| {
        (visible && game.custom_art(kind)).then(|| (game.library_art(kind), kind))
    })
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn opening_art_follows_visible_slots_and_ignores_catalog_fallbacks() {
    let mut game = Game::new("custom", "Test", Store::Local, (0, 0), 0, '-', "", None, 0);
    game.artwork = [None, Some("background"), Some("mark"), Some("icon")];
    let mut ws = workspace::Workspace::new(None, false);
    let keys = |ws: &workspace::Workspace| opening_art(&game, ws).map(|key| key.map(|k| k.0));
    assert_eq!(keys(&ws), [None, Some("background"), None, Some("icon")]);
    ws.active = true;
    assert!(opening_art(&game, &ws).contains(&Some(("icon", art::Kind::AppIcon(0)))));
    ws.close(workspace::Win::About);
    assert_eq!(keys(&ws), [None, None, Some("mark"), None]);
}

impl Panel {
    fn save_workspace(&self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        let snap = self.workspace.snapshot();
        self.owner.update(cx, |app, _| {
            app.rt.overlay.saved_workspace = Some((session, snap));
        });
    }

    fn new(
        owner: Entity<Launcher>,
        session: Session,
        game: Surface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Set the native + accessibility title without adding window chrome
        // or a taskbar entry to the overlay's WS_EX_TOOLWINDOW.
        window.set_window_title(&session.panel_title(owner.read(cx)));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self::watch_panel_pad(window, cx);
        cx.observe_window_activation(window, |panel, window, cx| {
            if !window.is_window_active() {
                panel.workspace.cancel_exit();
                panel.save_workspace(cx);
                panel.close_album(window, cx);
                window.remove_window();
            }
        })
        .detach();
        let social = |app: &Launcher, cx: &App| {
            (
                app.incoming_alert(),
                app.friend_stars_version(),
                app.overlay_steam_call(cx)
                    .map(|(id, i, state)| (id, i, state, app.overlay_deafened(id, cx))),
            )
        };
        let mut observed = social(owner.read(cx), cx);
        cx.observe_in(&owner, window, move |panel, app, w, cx| {
            panel.invalidate_people();
            panel.check_album(w, cx);
            let current = social(app.read(cx), cx);
            if observed != current {
                observed = current;
                cx.notify();
            }
            // End an obsolete conversation immediately, even before the
            // next overlay tick. Dropping Epic history also cancels its job.
            panel.chat.rebind(app.read(cx));
            if panel
                .chat
                .dialog
                .as_ref()
                .is_some_and(|d| !d.bound_to(app.read(cx)))
            {
                panel.chat.close();
                cx.notify();
            }
        })
        .detach();
        cx.on_release_in(window, |panel, w, cx| panel.close_album(w, cx))
            .detach();
        window.on_window_should_close(cx, move |window, cx| {
            crate::captures::clear(window, cx);
            if let Some(panel) = Surface::of(window) {
                game.resume_from(panel);
            }
            true
        });
        let resume_clock = owner.update(cx, |app, _| clock::attach(app, &session, game));
        let saved_ws = owner
            .read(cx)
            .rt
            .overlay
            .saved_workspace
            .as_ref()
            .and_then(|(s, l)| (s == &session).then(|| l.clone()));
        let chat = chat::Chat::new(clock::drafts(owner.read(cx), &session));
        let album = album::Album::bound(owner.read(cx), &session);
        let mut ws = workspace::Workspace::new(saved_ws, resume_clock);
        ws.active = workspace::is_fullscreen(window);
        if owner.update(cx, |app, _| {
            app.rt
                .overlay
                .switching
                .take_exit_request(&session, game, Instant::now())
        }) {
            ws.exit_notice(
                "Игра ещё открыта. Проверьте запрос на сохранение или выйдите через меню игры.",
            );
        }
        let app = owner.read(cx);
        if let Some(i) = session.game(app) {
            let assets = opening_art(&app.games[i], &ws);
            for key in assets.into_iter().flatten() {
                let _ = window.get_asset::<art::Art>(&key, cx);
            }
        }
        let tab = if resume_clock {
            Tab::Time
        } else {
            ws.top()
                .and_then(workspace::Win::tab)
                .unwrap_or(Tab::Friends)
        };
        Self {
            owner,
            session,
            game,
            focus,
            tab,
            friends: friends::Directory::default(),
            achievements: Default::default(),
            notes: Notes::default(),
            reading: reading::Browser::default(),
            chat,
            album,
            workspace: ws,
            pad: Default::default(),
        }
    }

    fn fetch_awards(&self, cx: &mut Context<Self>) {
        self.owner.update(cx, |app, cx| {
            if let Some(i) = self
                .award_game(app)
                .filter(|&i| !app.demo && (app.games[i].steam != 0 || app.has_epic_awards(i)))
            {
                app.fetch_game_achievements(i, cx);
            }
        });
    }

    fn restore_workspace(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        use workspace::Win;
        if !self.workspace.active || !w.is_window_active() {
            return;
        }
        if self.workspace.is_open(Win::About) || self.workspace.is_open(Win::Awards) {
            self.fetch_awards(cx);
        }
        if self.workspace.is_open(Win::Guides) {
            self.navigate_guide(reading::Command::Open, cx);
            if !self.reading.open {
                self.workspace.close(Win::Guides);
            }
        }
        if self.workspace.is_open(Win::Photos) {
            self.album_command(self.album.version, album::Command::Open, w, cx);
            if !self.album.open() {
                self.workspace.close(Win::Photos);
            }
        }
    }

    fn finish_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_workspace(cx);
        self.close_album(window, cx);
        if let Some(panel) = Surface::of(window) {
            self.game.resume_from(panel);
        }
        window.remove_window();
    }

    fn activate(&mut self, intent: &Intent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace.active
            && self.album.open()
            && !matches!(
                intent,
                Intent::Resume
                    | Intent::Tab(_)
                    | Intent::Album(..)
                    | Intent::ExitGame
                    | Intent::ConfirmExit(_)
                    | Intent::CancelExit
            )
        {
            return;
        }
        match intent {
            Intent::ExitGame => {
                if self.workspace.closing_overlay.is_some() {
                    return;
                }
                self.workspace.begin_exit();
                cx.notify();
            }
            Intent::CancelExit => {
                self.workspace.cancel_exit();
                cx.notify();
            }
            Intent::ConfirmExit(ticket) => {
                // Only an explicit choice in this particular prompt can close a game.
                if self.workspace.confirm_exit != Some(*ticket) {
                    return;
                }
                self.workspace.cancel_exit();
                let sent = window.is_window_active()
                    && self.workspace.closing_overlay.is_none()
                    && Surface::of(window).is_some_and(|source| {
                        source.visible_foreground()
                            && self.valid_close_target(cx)
                            && self.game.close_game_from(source)
                    });
                if !sent {
                    self.workspace.exit_notice("Не удалось отправить запрос на выход. Вернитесь в игру и выйдите через её меню.");
                    cx.notify();
                    return;
                }
                self.owner.update(cx, |app, _| {
                    app.rt.overlay.switching.record_exit_request(
                        &self.session,
                        self.game,
                        Instant::now(),
                    );
                });
                self.save_workspace(cx);
                self.close_album(window, cx);
                self.return_after_close(window, cx);
                window.remove_window();
            }
            Intent::ToggleWin(win) => {
                if self.workspace.top() == Some(*win) {
                    self.activate(&Intent::CloseWin(*win), window, cx);
                } else if self.workspace.is_open(*win) {
                    self.activate(&Intent::FocusWin(*win), window, cx);
                } else {
                    self.activate(&Intent::OpenWin(*win), window, cx);
                }
            }
            Intent::OpenWin(win) => {
                self.workspace.cancel_exit();
                self.workspace.cancel_overlay_close();
                if !self.workspace.is_open(*win) {
                    self.workspace.mark_win_open(*win);
                }
                self.workspace.open_and_focus(*win);
                if let Some(tab) = win.tab() {
                    self.tab = tab;
                }
                if matches!(win, workspace::Win::About | workspace::Win::Awards) {
                    self.fetch_awards(cx);
                }
                match win {
                    workspace::Win::Photos if !self.album.open() => {
                        let v = self.album.version;
                        self.album_command(v, album::Command::Open, window, cx);
                        if !self.album.open() {
                            self.workspace.close(*win);
                        }
                    }
                    workspace::Win::Guides if !self.reading.open => {
                        self.navigate_guide(reading::Command::Open, cx);
                        if !self.reading.open {
                            self.workspace.close(*win);
                        }
                    }
                    _ => {}
                }
                cx.notify();
            }
            Intent::CloseWin(win) => {
                let s = window.viewport_size();
                let animate =
                    self.workspace.active && workspace::should_animate(self.owner.read(cx));
                self.workspace.start_win_close(
                    *win,
                    f32::from(s.width),
                    f32::from(s.height),
                    animate,
                );
                match win {
                    workspace::Win::Photos => self.close_album(window, cx),
                    workspace::Win::Guides => self.reading.close(),
                    workspace::Win::Friends => self.chat.close(),
                    workspace::Win::Notes => self.notes.deleting = None,
                    _ => {}
                }
                if let Some(tab) = self.workspace.top().and_then(workspace::Win::tab) {
                    self.tab = tab;
                }
                cx.notify();
            }
            Intent::FocusWin(win) => {
                self.workspace.focus(*win);
                if let Some(tab) = win.tab() {
                    self.tab = tab;
                }
                cx.notify();
            }
            Intent::Album(version, command) => {
                self.notes.deleting = None;
                if self.workspace.active && matches!(command, album::Command::Open) {
                    self.workspace.open_and_focus(workspace::Win::Photos);
                }
                self.album_command(*version, *command, window, cx);
                if self.workspace.active && !self.album.open() {
                    self.workspace.close(workspace::Win::Photos);
                }
            }
            Intent::Clock(command) => {
                self.owner.update(cx, |app, _| {
                    clock::command(app, &self.session, *command, Instant::now())
                });
                cx.notify();
            }
            Intent::Resume => {
                if self.workspace.confirm_exit.is_some() {
                    self.workspace.cancel_exit();
                    self.pad.hide();
                }
                let animate =
                    self.workspace.active && workspace::should_animate(self.owner.read(cx));
                if animate {
                    self.toggle_animated_close(window, cx);
                } else {
                    self.finish_close(window, cx);
                }
            }
            Intent::Tab(tab) => {
                if self.workspace.active {
                    self.notes.deleting = None;
                    self.activate(&Intent::OpenWin(workspace::Win::from_tab(*tab)), window, cx);
                    return;
                }
                self.close_album(window, cx);
                self.reading.close();
                self.chat.close();
                self.friends.focused = false;
                self.achievements.focused = false;
                self.notes.deleting = None;
                if matches!(tab, Tab::Awards) {
                    self.fetch_awards(cx);
                }
                self.tab = *tab;
                cx.notify();
            }
            Intent::FriendsInGame(_) | Intent::FriendsUnread(_) | Intent::ClearFriendQuery => {
                self.friend_filter(intent, cx);
                cx.notify();
            }
            Intent::Awards(command) => self.award_command(command, cx),
            Intent::CancelDelete => {
                self.notes.deleting = None;
                cx.notify();
            }
            Intent::SaveNote | Intent::DeleteNote(..) => {
                self.owner
                    .update(cx, |app, _| self.notes.commit(app, &self.session, intent));
                cx.notify();
            }
            Intent::CopyNote(text) => {
                if self.session.game(self.owner.read(cx)).is_some() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    self.notes.deleting = None;
                    self.notes.message = Some("Текст скопирован");
                    cx.notify();
                }
            }
            Intent::Transfer(key, phase) => {
                self.owner.update(cx, |app, cx| {
                    if self.session.game(app).is_none() {
                        return;
                    }
                    if let Some(target) = Self::transfer_target(app, *key, *phase) {
                        app.manage_install(&target, false, cx);
                    }
                });
                cx.notify();
            }
            Intent::Chat(target) => {
                if let Some(dialog) = self.chat.dialog.as_ref().filter(|_| self.workspace.active) {
                    let ticket = dialog.ticket;
                    self.workspace.open_and_focus(workspace::Win::Friends);
                    self.tab = Tab::Friends;
                    self.switch_chat(ticket, target, window, cx);
                    cx.notify();
                } else {
                    self.open_chat(target, window, cx);
                }
            }
            Intent::Dialog(ticket, command) => self.dialog_command(*ticket, *command, window, cx),
            Intent::Guide(command) => {
                if self.workspace.active || self.chat.dialog.is_none() {
                    self.notes.deleting = None;
                    if matches!(command, reading::Command::Open) && self.workspace.active {
                        self.workspace.open_and_focus(workspace::Win::Guides);
                    }
                    self.navigate_guide(*command, cx);
                    if self.workspace.active && !self.reading.open {
                        self.workspace.close(workspace::Win::Guides);
                    }
                }
            }
            Intent::Profile(..)
            | Intent::Game
            | Intent::Friends
            | Intent::Downloads
            | Intent::Community => {
                let launcher = cx
                    .windows()
                    .into_iter()
                    .find_map(|h| h.downcast::<Launcher>());
                if let Some(handle) = launcher {
                    let _ = handle.update(cx, |app, main, cx| {
                        let Some(i) = self.session.game(app) else {
                            return;
                        };
                        if matches!(intent, Intent::Community) {
                            if self.guide_app(app).is_none() {
                                return;
                            }
                            if app.rt.couch.active {
                                app.end_couch(cx);
                            }
                            app.community_open(i, false, cx);
                            activate_dash_window(main, cx);
                            return;
                        }
                        let action = match intent {
                            Intent::Profile(target) => {
                                let Some(action) = target.profile_action(app) else {
                                    return;
                                };
                                action
                            }
                            Intent::Game => A::Go(P::Game(i)),
                            Intent::Friends => A::Go(P::Friends),
                            Intent::Downloads => A::Go(P::Downloads),
                            _ => return,
                        };
                        if app.rt.couch.active {
                            app.end_couch(cx);
                        }
                        app.act(action, cx);
                        activate_dash_window(main, cx);
                    });
                }
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        use workspace::Win;
        let key = &event.keystroke;
        // The panel has focus now. Resolve its local shortcut before nested views
        // and reverse tab navigation so Shift+Tab can also return to the game.
        if self.owner.read(cx).rt.prefs.overlay_shortcut.matches(key) {
            cx.stop_propagation();
            if !event.is_held {
                self.activate(&Intent::Resume, window, cx);
            }
            return;
        }
        if key.key == "f12" && key.modifiers == Modifiers::default() {
            cx.stop_propagation();
            if !event.is_held {
                self.capture_game_frame(window, cx);
            }
            return;
        }
        if self.pad_keyboard_event(event, window, cx) {
            return;
        }
        if let Some(ticket) = self.workspace.confirm_exit {
            cx.stop_propagation();
            if !event.is_held && key.modifiers == Modifiers::default() {
                if let Some(action) = self.workspace.exit_key(ticket, &key.key) {
                    self.activate(&action, window, cx);
                } else {
                    cx.notify();
                }
            }
            return;
        }
        if key.key == "f4"
            && key.modifiers
                == (Modifiers {
                    control: true,
                    ..Default::default()
                })
        {
            cx.stop_propagation();
            if !event.is_held {
                self.activate(&Intent::ExitGame, window, cx);
            }
            return;
        }
        let wide = self.workspace.active;
        let front = self.workspace.top();
        let active = if wide {
            front.and_then(Win::tab)
        } else {
            Some(self.tab)
        };
        if wide
            && key.key == "k"
            && key.modifiers
                == (Modifiers {
                    control: true,
                    ..Default::default()
                })
        {
            if !event.is_held {
                self.activate(&Intent::OpenWin(Win::Friends), window, cx);
                if self.chat.dialog.as_ref().is_none_or(|d| d.can_switch()) {
                    self.chat.close();
                    self.friend_key(event, window, cx);
                }
            }
            return;
        }
        if wide && key.key == "f4" && key.modifiers == Modifiers::default() {
            if !event.is_held && self.album_owner(self.owner.read(cx)).is_some() {
                self.activate(&Intent::OpenWin(Win::Photos), window, cx);
            }
            return;
        }
        // The older compact layout has a single route. In the workspace
        // only the front window may consume input, even with a chat open.
        if self.album.open() && key.key != "tab" && (!wide || front == Some(Win::Photos)) {
            self.album_key(event, window, cx);
            if wide && !self.album.open() {
                self.workspace.close(Win::Photos);
            }
            return;
        }
        if self.chat.dialog.is_some() && key.key != "tab" && (!wide || front == Some(Win::Friends))
        {
            self.chat_key(event, window, cx);
            return;
        }
        if self.reading.open && key.key != "tab" && (!wide || front == Some(Win::Guides)) {
            self.guide_key(event, cx);
            if wide && !self.reading.open {
                self.workspace.close(Win::Guides);
            }
            return;
        }
        if active == Some(Tab::Awards) && self.award_key(event, window, cx) {
            return;
        }
        match key.key.as_str() {
            "escape"
                if !event.is_held
                    && active == Some(Tab::Notes)
                    && self.notes.deleting.is_some() =>
            {
                self.activate(&Intent::CancelDelete, window, cx);
            }
            "f4" if !event.is_held && key.modifiers == Modifiers::default() => {
                self.activate(&self.album.action(album::Command::Open), window, cx);
            }
            "escape"
                if !event.is_held && active == Some(Tab::Friends) && self.friends.engaged() =>
            {
                self.friends = friends::Directory::default();
                cx.notify();
            }
            "escape" if !event.is_held => self.activate(&Intent::Resume, window, cx),
            "tab" => {
                if self.workspace.active {
                    if let Some(next) = self.workspace.cycle(key.modifiers.shift) {
                        if let Some(tab) = next.tab() {
                            self.tab = tab;
                        }
                    }
                    cx.notify();
                    return;
                }
                let i = TABS
                    .iter()
                    .position(|x| x.0 == self.tab)
                    .unwrap_or_default();
                let tab = TABS[(i + if key.modifiers.shift {
                    TABS.len() - 1
                } else {
                    1
                }) % TABS.len()]
                .0;
                self.activate(&Intent::Tab(tab), window, cx);
            }
            "enter" if active == Some(Tab::Notes) && !event.is_held => {
                self.activate(&Intent::SaveNote, window, cx)
            }
            _ if active == Some(Tab::Friends) => self.friend_key(event, window, cx),
            _ if active == Some(Tab::Notes) => {
                self.notes.type_key(key, cx);
                cx.notify();
            }
            _ => {}
        }
    }
}

const NOTE_LIMIT: usize = 240;
const MAX_NOTES: usize = 48;

#[derive(Default)]
struct Notes {
    editor: crate::messenger::Editor,
    message: Option<&'static str>,
    deleting: Option<(usize, String)>,
}

impl Notes {
    fn confirming(&self, index: usize, text: &str) -> bool {
        self.deleting
            .as_ref()
            .is_some_and(|(i, value)| *i == index && value == text)
    }

    fn type_key(&mut self, key: &Keystroke, cx: &mut App) {
        self.deleting = None;
        self.message = (!self.editor.edit(key, NOTE_LIMIT, cx))
            .then_some("В заметке может быть до 240 символов");
    }

    fn commit(&mut self, app: &mut Launcher, session: &Session, intent: &Intent) {
        if app.rt.loading || session.game(app).is_none() {
            self.message = Some("Дождитесь обновления библиотеки");
            return;
        }
        let previous = app.rt.prefs.overlay_notes.get(&session.uid).cloned();
        let mut next = previous.clone().unwrap_or_default();
        self.message = None;
        match intent {
            Intent::SaveNote => {
                self.deleting = None;
                let text = self.editor.text.trim();
                if text.is_empty() || text.chars().count() > NOTE_LIMIT {
                    return;
                }
                if next.len() >= MAX_NOTES {
                    self.message = Some("Уже есть 48 заметок. Удалите ненужную.");
                    return;
                }
                next.insert(0, text.into());
            }
            Intent::DeleteNote(index, text) if next.get(*index) == Some(text) => {
                if !self.confirming(*index, text) {
                    self.deleting = Some((*index, text.clone()));
                    return;
                }
                self.deleting = None;
                next.remove(*index);
            }
            _ => return,
        }
        let write = |prefs: &mut library::Prefs, rows: Option<Vec<String>>| {
            if let Some(rows) = rows.filter(|v| !v.is_empty()) {
                prefs.overlay_notes.insert(session.uid.clone(), rows);
            } else {
                prefs.overlay_notes.remove(&session.uid);
            }
        };
        write(&mut app.rt.prefs, Some(next));
        if !app.demo && app.rt.prefs.save(session.profile).is_err() {
            write(&mut app.rt.prefs, previous);
            self.message = Some("Не удалось сохранить заметки на этом ПК");
        } else {
            // Invalidate any older scan of this profile before it can replace our edit.
            app.rt.revision = app.rt.revision.wrapping_add(1);
            if matches!(intent, Intent::SaveNote) {
                self.editor = Default::default();
            }
        }
    }
}

#[cfg(feature = "previews")]
pub(crate) fn preview(app: &mut Launcher, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
    let replay = std::env::var_os("DASH_PREVIEW_OVERLAY_REPLAY").is_some();
    // Stress the virtual list with synthetic peers only, never real account data.
    if replay && app.demo && (1..500).contains(&app.rt.contacts.len()) {
        let contacts = &mut app.rt.contacts;
        let base = contacts.len();
        for n in base..500 {
            let mut peer = contacts[n % base].clone();
            peer.id = 100000 + n as u64;
            peer.name = format!("Friend {n}");
            contacts.push(peer);
        }
    }
    let epic = app.snapshot.as_deref() == Some("overlay-epic-awards");
    let game = if epic {
        let P::Awards(i) = app.page else { return div() };
        let Some(game) = app.games.get(i).filter(|_| app.epic_awards_selected(i)) else {
            return div();
        };
        game
    } else if album::scene(app) {
        &app.games[app.index("cyberpunk")]
    } else if matches!(app.snapshot.as_deref(), Some("overlay" | "overlay-awards")) {
        &app.games[app.index("arc")]
    } else {
        &app.games[0]
    };
    let tab = match app.snapshot.as_deref() {
        Some("overlay-awards" | "overlay-epic-awards") => Tab::Awards,
        Some("overlay-notes") => Tab::Notes,
        Some("overlay-downloads") => Tab::Downloads,
        Some("overlay-time") => Tab::Time,
        _ => Tab::Friends,
    };
    let owner = cx.entity();
    let session = Session {
        profile: app.rt.profile_key,
        uid: game.uid.clone(),
        store: if epic { Store::Epic } else { game.store },
    };
    let album = album::preview(app, &session);
    let achievements = layout::awards::preview(app, &session, tab);
    let mut ws = workspace::Workspace::new(None, tab == Tab::Time);
    let target_win = workspace::Win::from_tab(tab);
    if album::scene(app) {
        ws.open_and_focus(workspace::Win::Photos);
    } else if matches!(
        app.snapshot.as_deref(),
        Some("overlay-guide" | "overlay-guides")
    ) {
        ws.open_and_focus(workspace::Win::Guides);
    } else {
        ws.open_and_focus(target_win);
    }
    let panel = w.use_keyed_state("overlay-preview", cx, |_, cx| Panel {
        owner,
        game: Surface::PREVIEW,
        session,
        tab,
        friends: friends::preview(app, game),
        achievements,
        notes: Notes::default(),
        reading: reading::preview(app),
        chat: chat::preview(app),
        album,
        workspace: ws,
        pad: Default::default(),
        focus: cx.focus_handle(),
    });
    if replay {
        let drag_only = matches!(
            std::env::var("DASH_PREVIEW_OVERLAY_REPLAY").as_deref(),
            Ok("drag" | "drag-uncached")
        );
        let period = if drag_only { 80 } else { 160 };
        let step = crate::SCROLL_STEP.load(std::sync::atomic::Ordering::Relaxed) % period;
        let size = w.viewport_size();
        let (vw, vh) = (f32::from(size.width), f32::from(size.height));
        panel.update(cx, |panel, _| {
            let xy = |x: f32| gpui::point(px(x), px(120.));
            if step == 0 {
                panel
                    .workspace
                    .start_drag(workspace::Win::Friends, xy(vw), vw, vh);
            }
            if step < 80 {
                let x = (step as f32 - 40.).abs() / 40.;
                panel
                    .workspace
                    .move_drag(xy(vw * (0.65 + 0.35 * x)), vw, vh);
            } else {
                panel.workspace.end_drag();
                panel
                    .friends
                    .scroll
                    .scroll_to_item(10 * step.abs_diff(120), gpui::ScrollStrategy::Nearest);
            }
        });
    }
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .flex()
        .justify_center()
        .items_center()
        .bg(rgb(BG))
        .child(
            div()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .opacity(0.86)
                .child(
                    art::picture(game.key, art::Kind::Hero, 1920., 1080., 0.)
                        .size_full()
                        .max_w_full()
                        .max_h_full(),
                ),
        )
        .when(app.snapshot.as_deref() == Some("overlay-alert"), |d| {
            d.child(
                div()
                    .absolute()
                    .bottom(px(hotkey::MESSAGE_MARGIN))
                    .right(px(hotkey::MESSAGE_MARGIN))
                    .w(px(hotkey::MESSAGE_WIDTH))
                    .h(px(hotkey::MESSAGE_HEIGHT))
                    .child(layout::message_card(app.rt.prefs.overlay_shortcut)),
            )
        })
        .when(app.snapshot.as_deref() != Some("overlay-alert"), |d| {
            d.child(div().size_full().child(panel))
        })
}

#[cfg(all(test, feature = "previews"))]
mod tests {
    use super::{
        Intent, Launch, Launcher, Notes, Panel, Session, Shortcut, Store, Surface, Target,
        NOTE_LIMIT,
    };
    use crate::runtime;
    use gpui::prelude::*;
    use std::time::Instant;

    #[gpui::test]
    fn profile_click_uses_the_friend_service_and_rejects_stale_rows(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, cx| {
            app.demo = true;
            app.rt = runtime::Runtime::preview();
            app.preview_epic_friend(cx);
            let crate::D::Friend(i) = app.popup else {
                panic!("expected an Epic friend");
            };
            // Linked account data is intentionally scoped to the visible
            // profile. Close the preview before simulating the overlay click.
            let steam = app.epic_friend_steam(app.rt.contacts[i].id).unwrap();
            app.popup = crate::D::None;
            assert!(app.epic_friend_steam(app.rt.contacts[i].id).is_none());
            let target = super::chat::Target::new(app, i);
            let action = target.profile_action(app).unwrap();
            app.act(action, cx);
            assert_eq!(app.epic_friend_index(), Some(i));
            assert!(app.popup == crate::D::None);
            app.go_back();
            app.rt.egs.generation += 1;
            assert!(target.profile_action(app).is_none());
            app.rt.contacts[i].store = Store::Steam;
            app.rt.contacts[i].id = steam;
            let target = super::chat::Target::new(app, i);
            let action = target.profile_action(app).unwrap();
            app.act(action, cx);
            assert!(app.page == crate::P::Showcase && app.popup == crate::D::None);
            assert_eq!(app.profile_id(), Some(steam));
            app.rt.contacts.remove(i);
            assert!(target.profile_action(app).is_none());
        });
    }

    #[gpui::test]
    fn tray_overlay_follows_only_the_active_copy_on_a_merged_card(cx: &mut gpui::TestAppContext) {
        use crate::native::activity_index::Source;
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |a, _| {
            a.demo = false;
            let game = &mut a.games[0];
            let local = Launch {
                target: Target::Xbox("Family!Game".into()),
                dir: r"D:\XboxGames\One\Content".into(),
                bytes: 42,
            };
            let epic = Launch {
                target: Target::Epic("artifact".into()),
                dir: r"D:\Games\One".into(),
                bytes: 42,
            };
            let uid = game.uid.clone();
            game.sources = vec![epic.clone(), local.clone()];
            a.rt.external_games.insert(Source::new(&uid, &local));
            assert!(a.window_candidates().is_empty());
            a.rt.xbox_executables.insert(local.target.clone(), r"D:\Games\Two\One.exe".into());
            assert!(a.window_candidates().is_empty());
            a.rt.xbox_executables.insert(local.target.clone(), local.dir.join("One.exe"));
            let before = a.window_candidates();
            assert_eq!(before.len(), 1);
            let session = &before[0].session;
            assert_eq!(session.store, Store::Local);
            assert_eq!(session.running_game(a), Some(0));
            a.games[0].sources.reverse();
            assert!(a.window_candidates() == before);
            a.rt.external_games.clear();
            a.rt.external_games.insert(Source::new(&uid, &epic));
            assert_eq!(session.running_game(a), None);
            let next = a.window_candidates();
            assert_eq!(next.len(), 1);
            assert_eq!(next[0].session.store, Store::Epic);
            assert_eq!(next[0].session.running_game(a), Some(0));
            a.games[0].sources[1].dir.push("moved");
            assert!(a.window_candidates().is_empty());
        });
    }

    #[gpui::test]
    fn tray_overlay_survives_one_missing_external_sample_only(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let j = a.index("deadlock");
            a.sample_players(i, true, cx);
            a.demo = false;
            let steam = a.games[i].steam;
            let user = a.rt.user as u32;
            let epic = a.games[j].uid.clone();
            a.games[j].sources = vec![Launch {
                target: Target::Epic("sample".into()),
                dir: r"D:\Games\EpicSample".into(),
                bytes: 42,
            }];
            let epic = crate::native::activity_index::Source::new(&epic, &a.games[j].sources[0]);
            a.rt.external_games.insert(epic.clone());
            a.set_steam_activity(steam, user);
            let before = a.overlay_games();
            assert_eq!(before.len(), 2);
            super::clock::tick(a, &before, cx);
            let (send, updates) = async_channel::bounded(1);
            a.rt.overlay.updates = Some(send);
            a.refresh_overlay_shortcut();
            let first = updates.try_recv().unwrap();
            let empty = std::collections::HashSet::new();
            for _ in 0..2 {
                a.note_overlay_sample(0, 0, Some(&empty));
                a.rt.external_games.clear();
                a.set_steam_activity(0, 0);
                assert!(a.overlay_waiting_for_external());
                assert!(a.overlay_games() == before);
                // No synthetic play state or transfer of screenshot authority.
                assert!(!a.is_playing(&a.games[i]) && !a.is_playing(&a.games[j]));
                assert!(!a.rt.active_capture_owner(steam, &a.games[i].uid));
                for game in &before {
                    assert!(game.session.game(a).is_some());
                }
                a.refresh_overlay_shortcut();
                assert!(updates.is_empty() && a.current_overlay_watch(first.generation));

                // Recovery on the next sample must not rebind the hotkey.
                let next = std::collections::HashSet::from([epic.clone()]);
                a.note_overlay_sample(steam, user, Some(&next));
                a.rt.external_games = next;
                a.set_steam_activity(steam, user);
                a.refresh_overlay_shortcut();
                assert!(updates.is_empty());
            }
            a.note_overlay_sample(0, 0, Some(&empty));
            a.rt.external_games.clear();
            a.set_steam_activity(0, 0);
            a.note_overlay_sample(0, 0, Some(&empty));
            a.refresh_overlay_shortcut();
            assert!(updates.try_recv().unwrap().games.is_empty());
            assert!(before.iter().all(|c| c.session.game(a).is_none()));
            assert!(!a.overlay_waiting_for_external());
        });
    }

    #[gpui::test]
    fn tray_overlay_gap_is_scoped_to_account_path_and_profile(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            a.sample_players(i, true, cx);
            a.demo = false;
            let id = a.games[i].steam;
            let user = a.rt.user as u32;
            a.set_steam_activity(id, user);
            let before = a.overlay_games();
            assert_eq!(before.len(), 1);
            super::clock::tick(a, &before, cx);
            a.rt.overlay.watch.games = before.clone();
            a.note_overlay_sample(0, user.wrapping_add(1).max(1), None);
            assert!(a.rt.overlay.gap.is_empty());
            a.note_overlay_sample(0, 0, None);
            a.set_steam_activity(0, 0);
            let session = &before[0].session;
            assert_eq!(session.game(a), Some(i));

            let old = std::mem::replace(&mut a.games[i].sources[0].dir, r"D:\Games\Other".into());
            assert!(session.game(a).is_none() && a.overlay_games().is_empty());
            a.games[i].sources[0].dir = old;
            a.rt.profile_key += 1;
            assert!(session.game(a).is_none() && a.overlay_games().is_empty());
            a.rt.profile_key -= 1;
            a.rt.steam.id = a.rt.accounts.steam[0].id;
            assert!(session.game(a).is_none() && a.overlay_games().is_empty());
            a.rt.steam.id = Some(a.rt.user);
            a.set_steam_activity(id, user);
            a.note_overlay_sample(id, user + 1, None);
            a.set_steam_activity(id, user + 1);
            assert!(session.game(a).is_none() && a.overlay_games().is_empty());
        });
    }

    #[gpui::test]
    fn only_a_confirmed_enabled_session_can_bind(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, _| {
            let uid = app.games[0].uid.clone();
            app.games[0].sources = vec![Launch {
                target: Target::Steam(1),
                dir: r"D:\Games\Demo".into(),
                bytes: 42,
            }];
            assert!(app.overlay_games().is_empty());
            app.rt.playing.insert(uid.clone());
            app.rt.starting.insert(uid.clone());
            assert!(app.overlay_games().is_empty());
            app.rt.starting.remove(&uid);
            assert_eq!(app.overlay_games().len(), 1);
            let (send, updates) = async_channel::bounded(1);
            app.rt.overlay.updates = Some(send);
            app.refresh_overlay_shortcut();
            let first = updates.try_recv().unwrap().generation;
            assert!(app.current_overlay_watch(first));
            app.refresh_overlay_shortcut();
            assert!(updates.is_empty());

            app.rt.overlay.error = Some("Занято".into());
            app.rt.prefs.overlay_shortcut = Shortcut::ShiftF2;
            app.refresh_overlay_shortcut();
            assert!(app.rt.overlay.error.is_none());
            assert!(!app.current_overlay_watch(first));
            app.rt.prefs.overlay_shortcut = Shortcut::ShiftTab;
            app.refresh_overlay_shortcut();
            let latest = updates.try_recv().unwrap();
            assert_eq!(latest.shortcut, Shortcut::ShiftTab);
            assert!(!app.current_overlay_watch(first));
            assert!(app.current_overlay_watch(latest.generation));

            app.rt.prefs.disable_overlay = true;
            app.refresh_overlay_shortcut();
            assert!(updates.try_recv().unwrap().games.is_empty());
            assert_eq!(app.window_candidates().len(), 1);
            let session = app.window_candidates()[0].session.clone();
            assert!(session.game(app).is_none());
            assert_eq!(session.running_game(app), Some(0));
            assert!(!app.current_overlay_watch(latest.generation));
            app.rt.prefs.disable_overlay = false;
            app.rt.playing.remove(&uid);
            assert!(app.overlay_games().is_empty());
        });
    }

    #[gpui::test]
    fn notes_stay_with_the_game_and_profile(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        owner.update(cx, |app, _| {
            let session = Session {
                uid: app.games[0].uid.clone(),
                profile: app.rt.profile_key,
                store: Store::Steam,
            };
            let mut notes = Notes::default();
            assert!(notes.editor.replace("  Найти ключ  ", NOTE_LIMIT));
            notes.commit(app, &session, &Intent::SaveNote);
            assert_eq!(app.rt.prefs.overlay_notes[&session.uid], ["Найти ключ"]);
            let delete = Intent::DeleteNote(0, "Найти ключ".into());
            notes.commit(app, &session, &delete);
            assert_eq!(app.rt.prefs.overlay_notes.len(), 1);
            app.rt.profile_key += 1;
            notes.commit(app, &session, &delete);
            assert_eq!(app.rt.prefs.overlay_notes.len(), 1);
            app.rt.profile_key = session.profile;
            app.games.swap(0, 1);
            assert_eq!(session.game(app), Some(1));
            notes.commit(app, &session, &delete);
            assert!(app.rt.prefs.overlay_notes.is_empty());
        });
    }

    #[gpui::test]
    fn friends_in_game_filter_can_be_cleared_after_everyone_leaves(cx: &mut gpui::TestAppContext) {
        use gpui::{point, px, size, Modifiers};
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let session = owner.update(cx, |app, _| {
            app.rt = runtime::Runtime::preview();
            let first = &mut app.rt.contacts[0];
            first.game = app.games[0].title.clone();
            first.availability = crate::model::Availability::Online;
            Session {
                uid: app.games[0].uid.clone(),
                profile: app.rt.profile_key,
                store: Store::Steam,
            }
        });
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        let filter = point(px(62.), px(217.));
        ui.simulate_click(filter, Modifiers::default());
        panel.read_with(ui, |p, _| assert!(p.friends.in_game));
        owner.update(ui, |app, _| {
            for f in &mut app.rt.contacts {
                f.clear_presence();
            }
        });
        panel.update(ui, |_, cx| cx.notify());
        ui.simulate_click(filter, Modifiers::default());
        panel.read_with(ui, |p, _| assert!(!p.friends.in_game));
    }

    #[gpui::test]
    fn escape_cancels_note_removal_and_confirmation_is_bound_to_its_text(
        cx: &mut gpui::TestAppContext,
    ) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let session = owner.update(cx, |app, _| {
            let uid = app.games[0].uid.clone();
            app.rt
                .prefs
                .overlay_notes
                .insert(uid.clone(), vec!["Код".into()]);
            Session {
                uid,
                profile: app.rt.profile_key,
                store: Store::Steam,
            }
        });
        let uid = session.uid.clone();
        let window =
            cx.add_window(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        let delete = Intent::DeleteNote(0, "Код".into());
        window
            .update(cx, |p, w, cx| {
                p.activate(&Intent::Tab(super::Tab::Notes), w, cx);
                p.activate(&delete, w, cx);
                assert!(p.notes.confirming(0, "Код"));
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "escape");
        window
            .update(cx, |p, w, cx| {
                assert!(p.notes.deleting.is_none());
                p.activate(&delete, w, cx);
                owner.update(cx, |app, _| {
                    app.rt
                        .prefs
                        .overlay_notes
                        .insert(uid.clone(), vec!["Маршрут".into()]);
                });
                p.activate(&Intent::DeleteNote(0, "Маршрут".into()), w, cx);
                assert!(p.notes.confirming(0, "Маршрут"));
                p.activate(&Intent::Tab(super::Tab::Friends), w, cx);
                assert!(p.notes.deleting.is_none());
            })
            .unwrap();
        owner.read_with(cx, |app, _| {
            assert_eq!(app.rt.prefs.overlay_notes[&uid], ["Маршрут"])
        });
    }

    #[gpui::test]
    fn panel_tabs_save_and_close_without_closing_owner(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let session = owner.update(cx, |app, _| {
            app.rt = runtime::Runtime::preview();
            Session {
                uid: app.games[0].uid.clone(),
                profile: 0,
                store: Store::Steam,
            }
        });
        let uid = session.uid.clone();
        let window =
            cx.add_window(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        gpui::VisualTestContext::from_window(window.into(), cx)
            .simulate_resize(gpui::size(gpui::px(468.), gpui::px(608.)));
        cx.simulate_keystrokes(window.into(), "tab tab a b c enter");
        owner.update(cx, |app, _| {
            assert_eq!(app.rt.prefs.overlay_notes[&uid], ["abc"])
        });
        cx.simulate_keystrokes(window.into(), "tab tab escape");
        assert!(window.update(cx, |_, _, _| ()).is_err());
        assert!(owner.read_with(cx, |app, _| !app.games.is_empty()));
    }

    #[gpui::test]
    fn selected_shift_tab_returns_to_game_before_tab_navigation(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let session = owner.update(cx, |app, _| {
            app.rt.prefs.overlay_shortcut = Shortcut::ShiftTab;
            Session {
                uid: app.games[0].uid.clone(),
                profile: app.rt.profile_key,
                store: Store::Steam,
            }
        });
        let window =
            cx.add_window(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        gpui::VisualTestContext::from_window(window.into(), cx)
            .simulate_resize(gpui::size(gpui::px(468.), gpui::px(608.)));
        cx.simulate_keystrokes(window.into(), "shift-f2 tab");
        assert!(window
            .update(cx, |p, _, _| p.tab == super::Tab::Awards)
            .unwrap());
        cx.simulate_keystrokes(window.into(), "shift-tab");
        assert!(window.update(cx, |_, _, _| ()).is_err());
    }

    #[gpui::test]
    fn timer_survives_closed_panel_and_resumes_on_time_tab(cx: &mut gpui::TestAppContext) {
        use super::{
            clock::{self, Command},
            Tab,
        };
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let session = owner.read_with(cx, |app, _| Session {
            uid: app.games[0].uid.clone(),
            profile: app.rt.profile_key,
            store: Store::Steam,
        });
        let open = |cx: &mut gpui::TestAppContext| {
            cx.add_window(|w, cx| {
                Panel::new(owner.clone(), session.clone(), Surface::PREVIEW, w, cx)
            })
        };
        let panel = open(cx);
        panel
            .update(cx, |p, w, cx| {
                p.activate(&Intent::Tab(Tab::Time), w, cx);
                p.activate(&Intent::Clock(Command::Select(30)), w, cx);
                p.activate(&Intent::Clock(Command::ToggleTimer), w, cx);
            })
            .unwrap();
        cx.simulate_keystrokes(panel.into(), "escape");
        assert!(panel.update(cx, |_, _, _| ()).is_err());
        let reopened = open(cx);
        reopened
            .update(cx, |p, w, cx| {
                let clocks = clock::read(p.owner.read(cx), &session);
                assert!(p.tab == Tab::Time && clocks.timer.running());
                assert_eq!(clocks.minutes, 30);
                p.activate(&Intent::Clock(Command::ResetTimer), w, cx);
                assert!(clock::read(p.owner.read(cx), &session).timer.idle());
            })
            .unwrap();
    }
}
