//! Search and quick chat stay in the overlay. Keep a contact identity, never
//! the position in a list which can reorder on every incoming message.
use super::*;
use crate::messenger::Editor;
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const LIMIT: usize = 96;
pub(super) const ROW_HEIGHT: f32 = 59.;

#[derive(PartialEq, Eq)]
struct Scope {
    profile: u64,
    user: u64,
    steam: (Option<u64>, u64),
    epic: (String, u64),
}

#[derive(Default)]
pub(super) struct Directory {
    scope: Option<Scope>,
    cache: Presentation,
    pub editor: Editor,
    pub focused: bool,
    pub in_game: bool,
    pub unread_only: bool,
    pub selected: Option<chat::Target>,
    selected_row: usize,
    pub scroll: UniformListScrollHandle,
}

pub(super) struct Rows {
    pub order: Vec<usize>,
    pub same: HashSet<usize>,
    pub total: usize,
    pub online: usize,
    pub unread: usize,
}

// Shared by the floating windows between launcher notifications and clock
// ticks. Only presentation is cached. Actions still validate the live roster.
#[derive(Default)]
struct Presentation {
    list: Option<Filtered>,
    about: OnceCell<(bool, Vec<chat::Target>)>,
    games: RefCell<HashMap<usize, Playing>>,
}

struct Filtered {
    query: String,
    in_game: bool,
    unread_only: bool,
    rows: Rc<Rows>,
}

struct Playing {
    target: chat::Target,
    app: u32,
    game: String,
    detail: String,
    status: (String, u32),
}

impl Directory {
    pub fn render_rows(&mut self, app: &Launcher, game: &Game) -> Rc<Rows> {
        if let Some(list) = &self.cache.list {
            if list.query == self.editor.text
                && list.in_game == self.in_game
                && list.unread_only == self.unread_only
            {
                return list.rows.clone();
            }
        }
        self.refresh_rows(app, game)
    }

    fn refresh_rows(&mut self, app: &Launcher, game: &Game) -> Rc<Rows> {
        let rows = Rc::new(self.rows(app, game));
        self.cache.list = Some(Filtered {
            query: self.editor.text.clone(),
            in_game: self.in_game,
            unread_only: self.unread_only,
            rows: rows.clone(),
        });
        rows
    }

    pub fn about(&self, app: &Launcher, game: &Game) -> (bool, &[chat::Target]) {
        let (playing, targets) = self.cache.about.get_or_init(|| {
            let mut players: Vec<_> = app.players(game).take(6).collect();
            let playing = !players.is_empty();
            if !playing {
                players.extend(app.played_before(game).into_iter().take(6).map(|(i, _)| i));
            }
            let targets = players
                .into_iter()
                .map(|i| chat::Target::new(app, i))
                .collect();
            (playing, targets)
        });
        (*playing, targets)
    }

    pub fn status(&self, app: &Launcher, target: &chat::Target) -> (String, u32) {
        let i = target.slot;
        let f = &app.rt.contacts[i];
        // A hidden or private presence must never reuse a visible game name.
        if !f.playing() || app.blocked(f.app, &f.game) {
            return app.contact_status(i);
        }
        let mut games = self.cache.games.borrow_mut();
        if let Some(old) = games.get(&i) {
            if old.target == *target
                && old.app == f.app
                && old.game == f.game
                && old.detail == f.detail
            {
                return old.status.clone();
            }
        }
        let status = app.contact_status(i);
        games.insert(
            i,
            Playing {
                target: target.clone(),
                app: f.app,
                game: f.game.clone(),
                detail: f.detail.clone(),
                status: status.clone(),
            },
        );
        status
    }

    pub fn reconcile(&mut self, app: &Launcher) {
        let scope = Scope {
            profile: app.rt.profile_key,
            user: app.rt.user,
            steam: (app.rt.steam.id, app.rt.steam.generation),
            epic: (app.rt.egs.id.clone(), app.rt.egs.generation),
        };
        if self.scope.as_ref() != Some(&scope) {
            *self = Self {
                scope: Some(scope),
                ..Self::default()
            };
        }
    }

    pub fn engaged(&self) -> bool {
        self.focused || !self.editor.text.is_empty() || self.in_game || self.unread_only
    }

    pub fn rows(&self, app: &Launcher, game: &Game) -> Rows {
        let query = self.editor.text.trim().to_lowercase();
        let mut rows = Rows {
            order: Vec::new(),
            same: HashSet::new(),
            total: 0,
            online: 0,
            unread: 0,
        };
        // Resolve unread state and game membership once, even for large rosters.
        let mut ranked = Vec::with_capacity(app.rt.contacts.len());
        for (i, f) in app.rt.contacts.iter().enumerate() {
            if f.store == Store::Local || (!app.demo && f.id == 0) {
                continue;
            }
            rows.total += 1;
            let online = f.availability.online();
            let together = Launcher::same_game(f, game);
            if together {
                rows.same.insert(i);
            }
            rows.online += usize::from(online);
            let unread = app.rt.messenger.unread(f.store, app.peer(i).1) != 0;
            rows.unread += usize::from(unread);
            if (!self.in_game || together)
                && (!self.unread_only || unread)
                && (query.is_empty() || app.contact_matches(i, &query))
            {
                // The original position breaks ties without a second sort buffer.
                ranked.push((
                    !unread,
                    !app.friend_starred(i),
                    !together,
                    !online,
                    !f.playing(),
                    i,
                ));
            }
        }
        ranked.sort_unstable();
        rows.order = ranked.into_iter().map(|rank| rank.5).collect();
        rows
    }

    fn position(&self, app: &Launcher, rows: &Rows) -> Option<usize> {
        let target = self.selected.as_ref().filter(|t| t.current(app))?;
        rows.order.iter().position(|&i| i == target.slot)
    }

    pub fn check_selection(&mut self, app: &Launcher, rows: &Rows) {
        match self.position(app, rows) {
            // A new conversation can jump to the top without moving the peer's
            // identity. Don't continually override manual wheel scrolling.
            Some(row) if row != self.selected_row => {
                self.selected_row = row;
                self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
            }
            None => self.selected = None,
            _ => {}
        }
    }

    fn select(&mut self, app: &Launcher, game: &Game, step: isize) {
        let rows = self.refresh_rows(app, game);
        if rows.order.is_empty() {
            self.selected = None;
            return;
        }
        let last = rows.order.len() - 1;
        let next = if step == 0 {
            0
        } else if let Some(pos) = self.position(app, &rows) {
            pos.saturating_add_signed(step).min(last)
        } else if step < 0 {
            last
        } else {
            0
        };
        self.selected = Some(chat::Target::new(app, rows.order[next]));
        self.selected_row = next;
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
    }
}

impl Panel {
    pub(super) fn invalidate_people(&mut self) {
        self.workspace.invalidate_background();
        self.friends.cache = Presentation::default();
        if let Some(dialog) = &mut self.chat.dialog {
            dialog.shortcuts.take();
        }
    }

    pub(super) fn toggle_friend_star(
        &self,
        target: &chat::Target,
        change: crate::accounts::profiles::FriendMark,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        self.owner.update(cx, |app, cx| {
            if !self.can_act_on_friend(app, target, w) {
                return;
            }
            if self.friends.engaged() {
                let Some(i) = self.session.game(app) else {
                    return;
                };
                let rows = self.friends.rows(app, &app.games[i]);
                if !rows.order.contains(&target.slot) {
                    return;
                }
            }
            // Dispatch the original action. Recreating it could undo a change
            // just made in another window or after switching accounts.
            app.social_action(crate::social_actions::Action::Star(change), cx);
        });
    }

    pub(super) fn friend_filter(&mut self, intent: &Intent, cx: &Context<Self>) {
        let app = self.owner.read(cx);
        let Some(i) = self.session.game(app) else {
            return;
        };
        let state = &mut self.friends;
        state.reconcile(app);
        match intent {
            Intent::FriendsInGame(on) => state.in_game = *on,
            Intent::FriendsUnread(on) => state.unread_only = *on,
            Intent::ClearFriendQuery => {
                state.editor = Editor::default();
                state.focused = true;
            }
            _ => return,
        }
        state.scroll = UniformListScrollHandle::new();
        state.select(app, &app.games[i], 0);
    }

    pub(super) fn friend_key(&mut self, event: &KeyDownEvent, w: &Window, cx: &mut Context<Self>) {
        let app = self.owner.read(cx);
        let Some(i) = self.session.game(app) else {
            return;
        };
        let game = &app.games[i];
        let key = &event.keystroke;
        let ctrl = key.modifiers.control;
        if key.modifiers.alt || key.modifiers.platform || !self.focus.is_focused(w) {
            return;
        }
        let state = &mut self.friends;
        state.reconcile(app);
        match key.key.as_str() {
            "k" | "f" if ctrl => {
                state.focused = true;
                state.editor.select_all();
                state.select(app, game, 0);
            }
            "up" | "down" | "pageup" | "pagedown" if !ctrl => {
                state.focused = true;
                let step = if key.key.starts_with("page") {
                    let h = state.scroll.0.borrow().base_handle.bounds().size.height;
                    ((f32::from(h) / ROW_HEIGHT).floor() as isize).max(1)
                } else {
                    1
                };
                state.select(
                    app,
                    game,
                    if key.key.ends_with("up") { -step } else { step },
                );
            }
            "enter" if !ctrl && !event.is_held && !key.modifiers.shift => {
                // Validate both the current filters and the peer. An unread row
                // may have been cleared in another window since the last frame.
                let rows = state.rows(app, game);
                state.check_selection(app, &rows);
                if let Some(target) = state.selected.clone() {
                    self.open_chat(&target, w, cx);
                }
            }
            "enter" | "escape" | "f4" => return,
            _ if !state.focused && (ctrl || key.key == "insert") => return,
            _ => {
                let old = state.editor.text.clone();
                state.editor.edit(key, LIMIT, cx);
                if old != state.editor.text {
                    state.focused = true;
                    let app = self.owner.read(cx);
                    state.select(app, &app.games[i], 0);
                } else if !state.focused {
                    return;
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }
}

#[cfg(feature = "previews")]
pub(super) fn preview(app: &Launcher, game: &Game) -> Directory {
    let mut state = Directory::default();
    if app.snapshot.as_deref() == Some("overlay-search") {
        state.reconcile(app);
        state.focused = true;
        state.editor.replace("Steam", LIMIT);
        state.select(app, game, 0);
    }
    state
}

#[cfg(all(test, feature = "previews"))]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn setup(cx: &mut TestAppContext) -> (Entity<Launcher>, Session) {
        let owner = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.rt = runtime::Runtime::preview();
            let mut friend = app.rt.contacts[0].clone();
            friend.clear_presence();
            friend.store = Store::Steam;
            app.rt.contacts = (0..35)
                .map(|n| {
                    friend.id = 42 + n;
                    friend.name = format!("Fox {n}");
                    friend.clone()
                })
                .collect();
            app
        });
        let session = owner.read_with(cx, |app, _| Session {
            uid: app.games[0].uid.clone(),
            profile: app.rt.profile_key,
            store: app.games[0].store,
        });
        (owner, session)
    }

    #[gpui::test]
    fn roster_order_preserves_ties_and_counts_outside_the_filter(cx: &mut TestAppContext) {
        let (owner, _) = setup(cx);
        owner.update(cx, |app, _| {
            let game = &app.games[0];
            for index in [1, 2, 4, 6, 8] {
                let f = &mut app.rt.contacts[index];
                f.availability = crate::model::Availability::Online;
                f.game = game.title.clone();
            }
            app.rt.contacts[8].store = Store::Local;
            app.rt
                .messenger
                .incoming(Store::Steam, app.rt.contacts[6].id);
            app.rt
                .messenger
                .incoming(Store::Steam, app.rt.contacts[3].id);
            let mut directory = Directory::default();
            let rows = directory.rows(app, game);
            assert_eq!(rows.total, 34);
            assert_eq!(rows.unread, 2);
            assert_eq!(&rows.order[..5], &[6, 3, 1, 2, 4]);
            directory.in_game = true;
            directory.unread_only = true;
            let filtered = directory.rows(app, game);
            assert_eq!(filtered.order, [6]);
            assert_eq!(filtered.same.len(), 4);
            assert_eq!(filtered.online, rows.online);
            assert_eq!(filtered.unread, rows.unread);
        });
    }

    #[gpui::test]
    fn animation_reuses_rows_until_query_or_owner_changes(cx: &mut TestAppContext) {
        let (owner, session) = setup(cx);
        let window =
            cx.add_window(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        let filtered = window
            .update(cx, |p, _, cx| {
                let app = owner.read(cx);
                let game = &app.games[0];
                p.friends.reconcile(app);
                let rows = p.friends.render_rows(app, game);
                assert!(Rc::ptr_eq(&rows, &p.friends.render_rows(app, game)));
                p.friends.editor.replace("Fox 12", LIMIT);
                let filtered = p.friends.render_rows(app, game);
                assert!(!Rc::ptr_eq(&rows, &filtered));
                assert_eq!(filtered.order, vec![12]);
                filtered
            })
            .unwrap();
        owner.update(cx, |app, cx| {
            app.rt.contacts.swap(12, 20);
            app.rt.messenger.incoming(Store::Steam, 54);
            cx.notify();
        });
        window
            .update(cx, |p, _, cx| {
                let app = owner.read(cx);
                let rows = p.friends.render_rows(app, &app.games[0]);
                assert!(!Rc::ptr_eq(&filtered, &rows));
                assert_eq!(rows.order, vec![20]);
                assert_eq!(rows.unread, 1);
            })
            .unwrap();
    }

    #[gpui::test]
    fn cached_game_status_respects_privacy_and_account_changes(cx: &mut TestAppContext) {
        let (owner, _) = setup(cx);
        owner.update(cx, |app, _| {
            let mut state = Directory::default();
            state.reconcile(app);
            app.rt.contacts[0].availability = crate::model::Availability::Online;
            app.rt.contacts[0].game = app.games[0].title.clone();
            let target = chat::Target::new(app, 0);
            let before = state.status(app, &target);
            assert_eq!(state.cache.games.borrow().len(), 1);
            assert!(state.about(app, &app.games[0]).0);
            app.rt.contacts[0].availability = crate::model::Availability::Private;
            assert_ne!(before, state.status(app, &target));
            assert_eq!(state.status(app, &target), app.contact_status(0));
            app.rt.steam.generation += 1;
            state.reconcile(app);
            assert!(state.cache.games.borrow().is_empty());
            assert!(state.cache.about.get().is_none());
        });
    }

    #[gpui::test]
    fn stars_sort_by_service_without_losing_the_selected_chat(cx: &mut TestAppContext) {
        let (owner, session) = setup(cx);
        owner.update(cx, |app, _| {
            app.demo = true;
            app.rt.contacts[7].store = Store::Epic;
            app.rt.contacts[7].id = 42;
        });
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(374.), px(505.)));
        ui.simulate_keystrokes("ctrl-k f o x down");
        owner.update(ui, |app, cx| {
            app.preview_friend_stars(&[7, 2]);
            app.rt.messenger.incoming(Store::Steam, 74);
            cx.notify();
        });
        panel.read_with(ui, |p, cx| {
            let app = owner.read(cx);
            let rows = p.friends.rows(app, &app.games[0]);
            assert_eq!(&rows.order[..5], &[32, 2, 7, 0, 1]);
            assert_eq!(p.friends.position(app, &rows), Some(4));
        });
        ui.simulate_keystrokes("enter");
        panel.read_with(ui, |p, _| {
            assert_eq!(
                p.chat.dialog.as_ref().unwrap().target.peer,
                (Store::Steam, 43)
            );
        });
    }

    #[gpui::test]
    fn star_click_requires_the_same_user_and_action_version(cx: &mut TestAppContext) {
        let (owner, session) = setup(cx);
        owner.update(cx, |app, _| app.demo = true);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                let app = owner.read(cx);
                let target = chat::Target::new(app, 4);
                let Some(crate::social_actions::Action::Star(add)) = app.friend_star_action(4)
                else {
                    panic!("Missing preview star action")
                };
                p.toggle_friend_star(&target, add, w, cx);
                assert!(owner.read(cx).friend_starred(4));
                owner.update(cx, |app, _| app.preview_friend_stars(&[]));
                p.toggle_friend_star(&target, add, w, cx);
                assert!(!owner.read(cx).friend_starred(4));
                let Some(crate::social_actions::Action::Star(fresh)) =
                    owner.read(cx).friend_star_action(4)
                else {
                    panic!("Missing preview star action")
                };
                owner.update(cx, |app, _| app.rt.steam.generation += 1);
                p.toggle_friend_star(&target, fresh, w, cx);
                assert!(!owner.read(cx).friend_starred(4));
            })
        });
    }

    #[gpui::test]
    fn selection_survives_unread_sort_and_search_returns_after_chat(cx: &mut TestAppContext) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        ui.simulate_keystrokes("ctrl-k f o x down");
        owner.update(ui, |app, _| app.rt.messenger.incoming(Store::Steam, 74));
        panel.update(ui, |_, cx| cx.notify());
        ui.simulate_keystrokes("enter");
        panel.read_with(ui, |p, _| {
            let d = p.chat.dialog.as_ref().unwrap();
            assert_eq!(d.target.peer.1, 43);
            assert!(d.draft.editor.text.is_empty());
        });
        ui.simulate_keystrokes("escape");
        panel.read_with(ui, |p, _| {
            assert!(p.chat.dialog.is_none());
            assert_eq!(p.friends.editor.text, "fox");
        });
        ui.simulate_keystrokes("escape");
        panel.read_with(ui, |p, _| assert!(!p.friends.engaged()));
        ui.simulate_keystrokes("up");
        panel.read_with(ui, |p, _| {
            assert_eq!(p.friends.selected.as_ref().unwrap().peer.1, 76);
            assert!(p.friends.scroll.0.borrow().base_handle.offset().y < px(0.));
        });
        ui.simulate_keystrokes("pageup pagedown enter");
        panel.read_with(ui, |p, _| {
            assert_eq!(p.chat.dialog.as_ref().unwrap().target.peer.1, 76);
        });
    }

    #[gpui::test]
    fn cleared_unread_or_reused_slot_never_opens_the_next_chat(cx: &mut TestAppContext) {
        let (owner, session) = setup(cx);
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(374.), px(505.)));
        owner.update(ui, |app, _| app.rt.messenger.incoming(Store::Steam, 67));
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.activate(&Intent::FriendsUnread(true), w, cx);
                assert_eq!(p.friends.selected.as_ref().unwrap().peer.1, 67);
            })
        });
        owner.update(ui, |app, _| {
            app.rt.messenger = Default::default();
            app.rt.messenger.incoming(Store::Steam, 44);
        });
        ui.simulate_keystrokes("enter");
        panel.read_with(ui, |p, _| assert!(p.chat.dialog.is_none()));
        ui.simulate_keystrokes("escape f o x");
        owner.update(ui, |app, _| app.rt.contacts.swap(2, 3));
        ui.simulate_keystrokes("enter");
        panel.read_with(ui, |p, _| assert!(p.chat.dialog.is_none()));
        owner.update(ui, |app, _| app.rt.steam.generation += 1);
        ui.simulate_keystrokes("enter");
        panel.read_with(ui, |p, _| {
            assert!(!p.friends.engaged());
            assert!(p.chat.dialog.is_none());
        });
    }

    #[gpui::test]
    fn search_combines_service_name_and_only_visible_presence(cx: &mut TestAppContext) {
        let (owner, _) = setup(cx);
        owner.update(cx, |app, _| {
            let c = &mut app.rt.contacts[4];
            c.name = "Лисёнок".into();
            c.store = Store::Epic;
            c.availability = crate::model::Availability::Online;
            c.game = "Forest".into();
            let mut state = Directory::default();
            state.editor.replace("  EPIC   ЛиС  forest  ", LIMIT);
            assert_eq!(state.rows(app, &app.games[0]).order, vec![4]);
            app.rt.contacts[4].availability = crate::model::Availability::Private;
            assert!(state.rows(app, &app.games[0]).order.is_empty());
        });
    }
}
