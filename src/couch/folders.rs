//! Library navigation keeps the folder strip separate from the game grid.
//! The grid continues to use the same bound entries for search and actions.
use super::*;
use std::cmp::Reverse;
use std::collections::HashSet;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Sort {
    #[default]
    Relevance,
    Recent,
    Time,
    Name,
    ReverseName,
    Installed,
    Favorites,
}

impl Sort {
    const ALL: [Self; 7] = [
        Self::Relevance,
        Self::Recent,
        Self::Time,
        Self::Name,
        Self::ReverseName,
        Self::Installed,
        Self::Favorites,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Relevance => "По актуальности",
            Self::Recent => "Недавние запуски",
            Self::Time => "По времени в игре",
            Self::Name => "По названию · А–Я",
            Self::ReverseName => "По названию · Я–А",
            Self::Installed => "Сначала установленные",
            Self::Favorites => "Сначала избранное",
        }
    }
}

pub(crate) struct Folder {
    pub(super) slot: usize,
    account: (u64, u64, u64),
    pub name: String,
    pub special: u8,
    pub count: usize,
    pub covers: Vec<usize>,
}

impl Folder {
    fn current(&self, app: &Launcher) -> bool {
        self.account == (app.rt.session, app.rt.profile_key, app.rt.user)
            && app
                .studio
                .shelves
                .get(self.slot)
                .is_some_and(|s| s.special == self.special && s.name == self.name)
    }
}

#[derive(Default)]
pub(crate) struct Library {
    pub sort: Sort,
    pub tiles: Vec<Rc<Folder>>,
    pub cursor: Option<usize>,
    pub opened: Option<Rc<Folder>>,
}

impl State {
    fn library_active(&self) -> bool {
        self.active
            && self.tab == Tab::Library
            && self.card.is_none()
            && self.sheet.is_none()
            && self.search.edit.is_none()
            && self.chat.is_none()
            && self.awards.is_none()
            && self.photos.is_none()
            && self.wishes.is_none()
    }

    pub fn on_folder(&self) -> bool {
        self.tab == Tab::Library
            && self.folders.cursor.is_some()
            && self.search.edit.is_none()
            && !self.filtered()
    }
}

// Playing regularly is a better signal for a return than a single long session.
// Bound each signal so a years-old game with thousands of hours can move down.
fn relevance(g: &Game, play: Option<&library::Play>, now: u64) -> u64 {
    const DAY: u64 = 86_400;
    let last = g.stamp.max(play.map_or(0, |p| p.last));
    let age = now.saturating_sub(last);
    let recency = if last == 0 {
        0
    } else {
        10000 * 7 * DAY / age.saturating_add(7 * DAY)
    };
    let total = u64::from(g.time).max(play.map_or(0, |p| p.seconds / 60));
    let history = 260 * u64::from((1 + total).ilog2().min(17));
    let today = now / DAY;
    let days = play.map_or(0, |p| {
        p.days
            .range(today.saturating_sub(27)..=today)
            .filter(|(_, seconds)| **seconds > 0)
            .count() as u64
    });
    // Steam's two-week total can overlap the individual days recorded by DASH.
    let recent = if last == 0 || age <= 14 * DAY {
        u64::from(g.recent)
    } else {
        0
    };
    let returns = (days.min(10) * 480).max(recent.min(720) * 4);
    recency + history + returns + 900 * u64::from(g.favorite) + 600 * u64::from(g.installed())
}

fn member(kind: u8, g: &Game) -> bool {
    match kind {
        0 => true,
        1 => g.favorite,
        3 => g.installed(),
        _ => false,
    }
}

impl Launcher {
    pub(super) fn check_couch_folders(&mut self) {
        if self.rt.couch.tab != Tab::Library {
            return;
        }
        let folders = &self.rt.couch.folders;
        if folders
            .opened
            .as_ref()
            .or_else(|| folders.tiles.first())
            .is_some_and(|f| !f.current(self))
        {
            let state = &mut self.rt.couch;
            state.folders = Library::default();
            state.positions[Tab::Library as usize] = 0;
            state.rows.clear();
            state.revision = None;
        } else if self.rt.couch.search.edit.is_some() || self.rt.couch.filtered() {
            self.rt.couch.folders.cursor = None;
        }
    }

    pub(super) fn in_couch_folder(&self, i: usize) -> bool {
        self.rt.couch.tab != Tab::Library
            || self.rt.couch.folders.opened.as_ref().is_none_or(|f| {
                f.current(self)
                    && self.studio.shelves[f.slot].items.contains(&i)
                    && self.games.get(i).is_some_and(|g| member(f.special, g))
            })
    }

    pub(super) fn couch_library_page(&mut self, filter: usize) -> Vec<Entry> {
        let rows = self.couch_library_rows(filter);
        let state = &self.rt.couch;
        if state.folders.opened.is_none()
            && state.live_query().is_empty()
            && state.search.edit.is_none()
        {
            self.refresh_folder_tiles(&rows, filter);
        }
        rows
    }

    pub(super) fn order_couch_library(&self, ids: &mut Vec<(usize, usize)>, searching: bool) {
        let folders = &self.rt.couch.folders;
        if let Some(f) = &folders.opened {
            if !f.current(self) {
                ids.clear();
                return;
            }
            let items: HashSet<_> = self.studio.shelves[f.slot].items.iter().copied().collect();
            ids.retain(|&(i, _)| items.contains(&i) && member(f.special, &self.games[i]));
        }
        let order = folders.sort;
        if matches!(order, Sort::Name | Sort::ReverseName) {
            ids.sort_by_cached_key(|&(i, _)| self.games[i].title.to_lowercase());
            if order == Sort::ReverseName {
                ids.reverse();
            }
            return;
        }
        let now = library::now();
        ids.sort_by_cached_key(|&(i, score)| {
            let g = &self.games[i];
            let play = self.rt.prefs.played.get(&g.uid);
            let rank = match order {
                Sort::Relevance if searching => (false, score as u64),
                Sort::Recent => (false, g.stamp.max(play.map_or(0, |p| p.last))),
                Sort::Time => (
                    false,
                    u64::from(g.time).max(play.map_or(0, |p| p.seconds / 60)),
                ),
                Sort::Installed => (g.installed(), relevance(g, play, now)),
                Sort::Favorites => (g.favorite, relevance(g, play, now)),
                _ => (self.is_playing(g), relevance(g, play, now)),
            };
            (Reverse(rank), g.title.to_lowercase())
        });
    }

    fn refresh_folder_tiles(&mut self, rows: &[Entry], filter: usize) {
        let mut visible = vec![false; self.games.len()];
        for row in rows {
            if let Entry::Game(i, _) = row {
                visible[*i] = true;
            }
        }
        let mut tiles = Vec::new();
        for (slot, shelf) in self.studio.shelves.iter().enumerate() {
            if !matches!(shelf.special, 0 | 1 | 3) {
                continue;
            }
            let mut ids = HashSet::new();
            let mut covers = vec![];
            for &i in &shelf.items {
                if visible.get(i) == Some(&true)
                    && member(shelf.special, &self.games[i])
                    && ids.insert(i)
                    && covers.len() < 3
                {
                    covers.push(i);
                }
            }
            if ids.is_empty() && (filter != 0 || shelf.special != 0) {
                continue;
            }
            tiles.push(Rc::new(Folder {
                slot,
                account: (self.rt.session, self.rt.profile_key, self.rt.user),
                name: shelf.name.clone(),
                special: shelf.special,
                count: ids.len(),
                covers,
            }));
        }
        tiles.sort_by_key(|f| f.special);
        let folders = &mut self.rt.couch.folders;
        folders.cursor = folders
            .cursor
            .and_then(|n| folders.tiles.get(n))
            .and_then(|old| {
                tiles
                    .iter()
                    .position(|f| f.slot == old.slot && f.name == old.name)
            });
        folders.tiles = tiles;
    }

    pub(crate) fn couch_sort(&mut self, order: Option<Sort>) {
        let state = &mut self.rt.couch;
        if !state.library_active() || self.popup != D::None {
            return;
        }
        if let Some(sort) = order {
            state.folders.sort = sort;
            state.folders.cursor = None;
            self.reset_library_grid();
        } else {
            let mut sheet = Sheet::new("Сортировка", "Порядок игр в библиотеке и папках");
            for sort in Sort::ALL {
                let active = state.folders.sort == sort;
                if active {
                    sheet.selected = sheet.choices.len();
                }
                sheet.push(
                    if active { "check" } else { "sort" },
                    sort.label(),
                    Order::Sort(Some(sort)),
                );
            }
            state.sheet = Some(sheet);
        }
    }

    fn reset_library_grid(&mut self) {
        let state = &mut self.rt.couch;
        state.positions[Tab::Library as usize] = 0;
        state.rows.clear();
        state.revision = None;
        self.couch_refresh();
    }

    fn enter_folder(&mut self, n: usize) {
        let Some(f) = self
            .rt
            .couch
            .folders
            .tiles
            .get(n)
            .filter(|f| f.current(self))
            .cloned()
        else {
            return;
        };
        let folders = &mut self.rt.couch.folders;
        folders.cursor = None;
        folders.opened = Some(f);
        self.reset_library_grid();
    }

    pub(crate) fn pick_couch_folder(&mut self, folder: &Rc<Folder>, open: bool, cx: &mut Cx) {
        let state = &self.rt.couch;
        if !state.library_active()
            || state.filtered()
            || state.folders.opened.is_some()
            || self.popup != D::None
        {
            return;
        }
        if let Some(n) = state
            .folders
            .tiles
            .iter()
            .position(|f| Rc::ptr_eq(f, folder) && f.current(self))
        {
            if open {
                self.enter_folder(n);
            } else {
                self.rt.couch.folders.cursor = Some(n);
                self.rt.couch.select(0, false);
                self.bind_couch_action();
            }
            cx.notify();
        }
    }

    pub(super) fn couch_folder_input(&mut self, button: Pad) -> bool {
        let state = &self.rt.couch;
        if state.tab != Tab::Library || state.filtered() {
            return false;
        }
        if let Some(opened) = &state.folders.opened {
            if button == Pad::B
                || (button == Pad::Up && state.index() < state.cols.max(1))
                || (button == Pad::A && state.rows.is_empty() && state.filter() == 0)
            {
                let cursor = state
                    .folders
                    .tiles
                    .iter()
                    .position(|f| Rc::ptr_eq(f, opened));
                let folders = &mut self.rt.couch.folders;
                folders.opened = None;
                folders.cursor = cursor;
                self.reset_library_grid();
                return true;
            }
            return false;
        }
        let count = state.folders.tiles.len();
        if let Some(n) = state.folders.cursor {
            let next = match button {
                Pad::Left => Some(n.saturating_sub(1)),
                Pad::Right => Some((n + 1).min(count.saturating_sub(1))),
                Pad::LT => Some(0),
                Pad::RT => Some(count.saturating_sub(1)),
                Pad::Down if !state.rows.is_empty() => None,
                Pad::A => {
                    self.enter_folder(n);
                    return true;
                }
                Pad::X => {
                    self.couch_sort(None);
                    return true;
                }
                _ => return false,
            };
            self.rt.couch.folders.cursor = next;
        } else if button == Pad::Up && state.index() < state.cols.max(1) && count > 0 {
            self.rt.couch.folders.cursor = Some(0);
        } else {
            return false;
        }
        self.bind_couch_action();
        true
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_library(&mut self, w: &mut Window, cx: &mut Cx) {
        self.toggle_couch(cx);
        self.couch_tab(Tab::Library, cx);
        let name = self.snapshot.as_deref().unwrap_or_default();
        if name.starts_with("couch-splash") {
            let local = name.ends_with("-local");
            self.enter_folder(0);
            self.rt.couch.select(1, false);
            let Some(Entry::Game(i, uid)) = self.rt.couch.focused().cloned() else {
                return;
            };
            if local {
                self.games[i].store = Store::Local;
                self.games[i].key = "custom";
                self.games[i].artwork = [None; 4];
            }
            // Let GPUI paint the grid first. Asset requests need the view
            // stack of a real render, which is not available during setup.
            cx.on_next_frame(w, move |app, _, cx| {
                app.rt.starting.insert(uid.clone());
                app.begin_couch_splash(&uid);
                cx.notify();
            });
        } else if name.ends_with("couch-sort") {
            self.couch_sort(None);
        } else if name.ends_with("couch-folder") {
            self.enter_folder(0);
        } else {
            self.couch_input(Pad::Up, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn setup(app: &mut Launcher, cx: &mut Cx) {
        app.games.truncate(4);
        let now = library::now();
        for (i, game) in app.games.iter_mut().enumerate() {
            game.title = ["Zulu", "Beta", "Alpha", "Hidden"][i].into();
            game.owned = true;
            game.favorite = i == 2;
            game.drive = if i == 0 { 'D' } else { '-' };
            game.recent = 0;
            game.stamp = now - [1, 180, 7, 0][i] * 86400;
            game.time = [60, 20000, 25, 100000][i];
        }
        app.rt.prefs.hidden.insert(app.games[3].uid.clone());
        app.studio.shelves = vec![
            Shelf::new("Co-op", vec![0, 1, 1, 3, 70], 0),
            Shelf::new("Solo", vec![1, 2], 0),
            Shelf::new("Empty", vec![3], 0),
            Shelf::new("All", vec![0, 1, 2, 3], 2),
        ];
        app.begin_couch(cx);
        app.couch_tab(Tab::Library, cx);
    }

    fn ids(app: &Launcher) -> Vec<usize> {
        app.rt
            .couch
            .rows
            .iter()
            .map(|e| match e {
                Entry::Game(i, _) => *i,
                _ => panic!("unexpected library row"),
            })
            .collect()
    }

    #[gpui::test]
    fn couch_splash_starts_at_a_folder_tile_and_back_keeps_the_request(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            setup(a, cx);
            a.enter_folder(0);
            a.rt.couch.select(1, false);
            let _ = a.couch_view(1280., 720., cx);
            let (i, frame) = a.rt.couch.painted_tile.get().unwrap();
            let uid = a.games[i].uid.clone();
            a.rt.starting.insert(uid.clone());
            a.begin_couch_splash(&uid);
            assert!(a.sync_couch_splash());
            assert_eq!(a.rt.couch.splash.as_ref().unwrap().origin, Some(frame));
            a.couch_input(Pad::Left, cx);
            a.couch_input(Pad::A, cx);
            assert_eq!(a.rt.couch.index(), 1);
            assert_eq!(a.couch_splash_uid(), Some(uid.as_str()));
            a.couch_input(Pad::B, cx);
            assert!(a.couch_splash_uid().is_none());
            assert!(a.rt.couch.folders.opened.is_some());
            assert!(a.rt.starting.remove(&uid));
            a.rt.playing.insert(uid.clone());
            a.begin_couch_splash(&uid);
            assert!(!a.sync_couch_splash() && a.rt.playing.contains(&uid));
        });
    }

    #[gpui::test]
    fn couch_splash_tracks_its_game_and_drops_on_error_or_profile_change(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let uid = a.games[0].uid.clone();
            a.begin_couch_splash(&uid);
            assert!(a.rt.couch.splash.is_none());
            setup(a, cx);
            a.rt.starting.insert(uid.clone());
            a.begin_couch_splash(&uid);
            a.games.swap(0, 1);
            assert!(a.sync_couch_splash());
            assert_eq!(a.rt.couch.splash.as_ref().unwrap().index, 1);
            assert!(!a.end_couch_splash("another-game"));
            a.rt.starting.remove(&uid);
            assert!(!a.sync_couch_splash() && a.rt.couch.splash.is_none());
            a.rt.playing.insert(uid.clone());
            a.begin_couch_splash(&uid);
            assert!(a.end_couch_splash(&uid));
            a.begin_couch_splash(&uid);
            a.rt.profile_key = a.rt.profile_key.wrapping_add(1);
            assert!(!a.sync_couch_splash() && a.rt.couch.splash.is_none());
        });
    }

    #[gpui::test]
    fn library_sorting_respects_play_history_filtering_and_explicit_order(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            setup(a, cx);
            assert_eq!(ids(a), [0, 2, 1]);
            let now = library::now();
            let play = a.rt.prefs.played.entry(a.games[2].uid.clone()).or_default();
            for d in 7..17 {
                play.record(now - 86400 * d, 600, true);
            }
            a.couch_sort(Some(Sort::Relevance));
            assert_eq!(ids(a), [2, 0, 1]);
            for (sort, expected) in [
                (Sort::Recent, [0, 2, 1]),
                (Sort::Time, [1, 2, 0]),
                (Sort::Name, [2, 1, 0]),
                (Sort::ReverseName, [0, 1, 2]),
                (Sort::Favorites, [2, 0, 1]),
                (Sort::Installed, [0, 2, 1]),
            ] {
                a.couch_sort(Some(sort));
                assert_eq!(ids(a), expected);
            }
            a.couch_input(Pad::Y, cx);
            a.couch_input(Pad::Up, cx);
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_input(Pad::A, cx);
            a.couch_input(Pad::Down, cx);
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.folders.sort == Sort::Favorites);
            assert_eq!(a.rt.couch.filter(), 0);
        });
    }

    #[gpui::test]
    fn folders_share_visible_games_and_restore_focus_without_launching(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            setup(a, cx);
            let tiles = &a.rt.couch.folders.tiles;
            assert_eq!(tiles.len(), 3);
            assert_eq!(tiles[0].covers, [0, 1]);
            assert_eq!(tiles[0].count, 2);
            assert_eq!(tiles[2].count, 0);
            let stale = tiles[0].clone();
            a.couch_input(Pad::Up, cx);
            assert!(a.rt.couch.focused().is_none());
            a.couch_input(Pad::Right, cx);
            a.couch_input(Pad::A, cx);
            assert_eq!(ids(a), [2, 1]);
            a.couch_input(Pad::Right, cx);
            assert_eq!(a.rt.couch.index(), 1);
            a.couch_input(Pad::Back, cx);
            a.type_couch_search("Zulu");
            assert!(ids(a).is_empty());
            a.couch_input(Pad::B, cx);
            assert_eq!(a.rt.couch.index(), 1);
            a.couch_input(Pad::B, cx);
            assert_eq!(a.rt.couch.folders.cursor, Some(1));
            assert_eq!(ids(a), [0, 2, 1]);
            a.pick_couch_folder(&stale, true, cx);
            assert!(a.rt.couch.folders.opened.is_none());
            let empty = a.rt.couch.folders.tiles[2].clone();
            a.pick_couch_folder(&empty, true, cx);
            assert!(ids(a).is_empty());
            a.couch_input(Pad::B, cx);
            let first = a.rt.couch.rows[0].clone();
            let binding = a.couch_action_binding(&first);
            a.couch_pick(Tab::Library, 0, &first, cx);
            assert!(!a.rt.couch.on_folder());
            assert!(a.rt.playing.is_empty() && a.rt.opened.is_empty() && a.popup == D::None);
            let folder = a.rt.couch.folders.tiles[0].clone();
            a.pick_couch_folder(&folder, true, cx);
            assert_eq!(ids(a), [0, 1]);
            assert!(a.couch_action_binding(&first) != binding);
            a.rt.profile_key = a.rt.profile_key.wrapping_add(1);
            assert!(!a.couch_valid());
            a.couch_refresh();
            assert!(a.rt.couch.folders.opened.is_none());
        });
    }
}
