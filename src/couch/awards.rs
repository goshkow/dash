//! Keep the shelf and the desktop where the player left them. The browser
//! stores raw achievement indices so dates, icons and details always agree.
use super::*;
use gpui::ScrollHandle;

const VISIBLE: usize = 5;

#[derive(Clone, Copy)]
pub(crate) enum AwardPress {
    Button(Pad),
    Filter(usize),
    Pick(usize),
}

// A merged tile can have both services and multiple owners. An index or a
// store name alone cannot identify the account or the Epic edition displayed.
enum Source {
    Steam {
        app: u32,
        user: u64,
        generation: u64,
        owner: Option<(u64, u64)>,
    },
    Epic {
        slot: u64,
        account: String,
        license: String,
        session: Option<std::sync::Weak<egs_api::EpicGames>>,
    },
}

impl Source {
    fn current(app: &Launcher, i: usize) -> Self {
        if let Some((player, key)) = app.selected_epic_player(i) {
            return Self::Epic {
                slot: player.generation,
                account: player.id.clone(),
                license: key.to_owned(),
                session: player.session.as_ref().map(std::sync::Arc::downgrade),
            };
        }
        let id = app.games[i].steam;
        Self::Steam {
            app: id,
            user: app.rt.user,
            generation: app.rt.steam.generation,
            owner: app.award_identity(id),
        }
    }

    fn matches(&self, app: &Launcher, i: usize) -> bool {
        match (self, app.selected_epic_player(i)) {
            (
                Self::Epic {
                    slot,
                    account,
                    license,
                    session,
                },
                Some((player, key)),
            ) => {
                *slot == player.generation
                    && account == &player.id
                    && license == key
                    && match (session, &player.session) {
                        (Some(old), Some(active)) => old.ptr_eq(&std::sync::Arc::downgrade(active)),
                        (None, None) => cfg!(any(test, feature = "previews")),
                        _ => false,
                    }
            }
            (
                Self::Steam {
                    app: id,
                    user,
                    generation,
                    owner,
                },
                None,
            ) => {
                let g = &app.games[i];
                *id == g.steam && *user == app.rt.user && *generation == app.rt.steam.generation
                    && *owner == app.award_identity(*id)
                    // An untagged imported summary belongs only to the primary player.
                    && match owner {
                        Some((_, id)) => g.award_account.unwrap_or(app.rt.user) == *id,
                        None => g.award_account.is_none(),
                    }
            }
            _ => false,
        }
    }
}

pub(crate) struct AwardBrowser {
    pub ticket: u64,
    pub game: usize,
    uid: String,
    profile: u64,
    source: Source,
    pub counts: [usize; 3],
    pub filter: usize,
    pub rows: Vec<usize>,
    positions: [usize; 3],
    focus: Option<(String, Option<String>)>,
    pub reader: Option<ScrollHandle>,
    changed: Instant,
    pub progress: f32,
}

impl AwardBrowser {
    fn new(app: &Launcher, i: usize) -> Self {
        let g = &app.games[i];
        let mut browser = Self {
            ticket: 0,
            game: i,
            uid: g.uid.clone(),
            profile: app.rt.profile_key,
            source: Source::current(app, i),
            counts: [0; 3],
            filter: 0,
            rows: Vec::new(),
            positions: [0; 3],
            focus: None,
            reader: None,
            changed: Instant::now(),
            progress: 1.,
        };
        browser.refresh(app.active_awards(i));
        browser.changed();
        browser
    }

    pub fn epic(&self) -> bool {
        matches!(&self.source, Source::Epic { .. })
    }

    fn resolve(&self, app: &Launcher) -> Option<usize> {
        if self.profile != app.rt.profile_key {
            return None;
        }
        let identity = |g: &Game| g.uid == self.uid;
        let i = if app.games.get(self.game).is_some_and(identity) {
            self.game
        } else {
            app.games.iter().position(identity)?
        };
        // A rescan alone is fine, but a different account/source is not.
        (app.visible(&app.games[i]) && self.source.matches(app, i)).then_some(i)
    }

    pub fn position(&self) -> usize {
        self.positions[self.filter]
    }

    pub fn selected(&self) -> Option<usize> {
        self.rows.get(self.position()).copied()
    }

    pub fn visible(&self) -> &[usize] {
        let first = self
            .position()
            .saturating_sub(VISIBLE / 2)
            .min(self.rows.len().saturating_sub(VISIBLE));
        &self.rows[first..(first + VISIBLE).min(self.rows.len())]
    }

    pub fn paged(&self) -> bool {
        self.rows.len() > VISIBLE
    }

    fn changed(&mut self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        self.changed = Instant::now();
    }

    fn remember(&mut self, awards: &[Award]) {
        self.focus = self.selected().map(|n| {
            let a = &awards[n];
            (a.name.clone(), a.remote.clone())
        });
        self.reader = None;
        self.changed();
    }

    fn refresh(&mut self, awards: &[Award]) {
        let before = self.selected();
        let counts = self.counts;
        self.rows.clear();
        self.counts = [awards.len(), 0, 0];
        for (n, award) in awards.iter().enumerate() {
            let group = if award.earned { 1 } else { 2 };
            self.counts[group] += 1;
            if self.filter == 0 || self.filter == group {
                self.rows.push(n);
            }
        }
        self.positions[self.filter] = self.position().min(self.rows.len().saturating_sub(1));
        // A live update can insert rows, reorder them, or move an achievement
        // out of the selected filter. Prefer the same occurrence among ties.
        let matches = |n: usize| {
            let a = &awards[n];
            self.focus
                .as_ref()
                .is_some_and(|(name, url)| a.name == *name && a.remote == *url)
        };
        if !self.selected().is_some_and(matches) {
            if let Some(pos) = self.rows.iter().position(|&n| matches(n)) {
                self.positions[self.filter] = pos;
            } else if self.focus.is_some() || !self.rows.is_empty() {
                self.remember(awards);
                return;
            }
        }
        if before != self.selected() || counts != self.counts {
            self.changed();
        }
    }

    fn set_filter(&mut self, filter: usize, awards: &[Award]) {
        if !awards.is_empty() && filter < self.counts.len() && filter != self.filter {
            self.filter = filter;
            self.focus = None;
            self.refresh(awards);
            self.changed();
        }
    }

    fn select(&mut self, pos: usize, awards: &[Award]) {
        let pos = pos.min(self.rows.len().saturating_sub(1));
        if pos != self.position() {
            self.positions[self.filter] = pos;
            self.remember(awards);
        }
    }

    fn read(&mut self, button: Pad) {
        let Some(handle) = &self.reader else { return };
        let offset = f32::from(handle.offset().y);
        let max = f32::from(handle.max_offset().y).max(0.);
        let page = f32::from(handle.bounds().size.height).max(60.) * 0.87;
        let dy = match button {
            Pad::Up => page * 0.16,
            Pad::Down => -page * 0.16,
            Pad::LT => page,
            Pad::RT => -page,
            Pad::A | Pad::B | Pad::Back => {
                self.reader = None;
                self.changed();
                return;
            }
            _ => return,
        };
        handle.set_offset(point(px(0.), px((offset + dy).clamp(-max, 0.))));
    }
}

impl Launcher {
    pub(crate) fn has_couch_awards(&self, i: usize) -> bool {
        self.games[i].steam != 0
            || self.has_epic_awards(i)
            || !self.active_awards(i).is_empty()
            || self.active_trophies(i).is_some()
    }

    pub(super) fn open_couch_awards(&mut self, i: usize, cx: &mut Cx) {
        if !self.rt.couch.active
            || self.popup != D::None
            || !self
                .games
                .get(i)
                .is_some_and(|g| self.visible(g) && self.has_couch_awards(i))
        {
            return;
        }
        self.fetch_game_achievements(i, cx);
        self.rt.couch.awards = Some(AwardBrowser::new(self, i));
        cx.notify();
    }

    pub(super) fn check_couch_awards(&mut self) -> bool {
        let Some(mut browser) = self.rt.couch.awards.take() else {
            return true;
        };
        let Some(i) = browser.resolve(self) else {
            return false;
        };
        browser.game = i;
        browser.refresh(self.active_awards(i));
        self.rt.couch.awards = Some(browser);
        true
    }

    pub(super) fn prepare_couch_awards(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        self.check_couch_awards();
        let Some(browser) = self.rt.couch.awards.as_mut() else {
            return false;
        };
        let t = if self.motion && w.is_window_active() {
            (browser.changed.elapsed().as_secs_f32() / 0.19).min(1.)
        } else {
            1.
        };
        browser.progress = 1. - (1. - t).powi(3);
        // The text extent is available after layout, even with motion disabled.
        if t < 1.
            || browser
                .reader
                .as_ref()
                .is_some_and(|r| r.bounds().size.height == px(0.))
        {
            w.request_animation_frame();
        }
        let key = self.games[browser.game].library_art(art::Kind::Soft);
        self.remember_art(key, w, cx);
        true
    }

    pub(crate) fn couch_awards_command(&mut self, ticket: u64, command: AwardPress, cx: &mut Cx) {
        if !self.rt.couch.active || self.popup != D::None || self.rt.couch.sheet.is_some() {
            return;
        }
        if !self.check_couch_awards() {
            cx.notify();
            return;
        }
        let Some(mut browser) = self.rt.couch.awards.take_if(|b| b.ticket == ticket) else {
            return;
        };
        self.rt.updater.activity();
        let i = browser.game;
        let awards = self.active_awards(i);
        let pos = browser.position();
        match command {
            AwardPress::Button(key) if browser.reader.is_some() => browser.read(key),
            _ if browser.reader.is_some() => (),
            AwardPress::Button(Pad::B | Pad::Back) => {
                cx.notify();
                return;
            }
            AwardPress::Button(Pad::Y) => {
                if let Some((slot, _, _, true)) = self.active_award_player(i) {
                    if self.cycle_game_player(i, slot, cx) {
                        browser = AwardBrowser::new(self, i);
                    }
                }
            }
            AwardPress::Button(Pad::LT) => browser.select(pos.saturating_sub(VISIBLE), awards),
            AwardPress::Button(Pad::RT) => browser.select(pos + VISIBLE, awards),
            AwardPress::Button(Pad::Down) => browser.select(pos + 1, awards),
            AwardPress::Button(Pad::Up) => browser.select(pos.saturating_sub(1), awards),
            AwardPress::Button(Pad::Left | Pad::LB) => {
                browser.set_filter((browser.filter + 2) % 3, awards)
            }
            AwardPress::Button(Pad::Right | Pad::RB) => {
                browser.set_filter((browser.filter + 1) % 3, awards)
            }
            AwardPress::Filter(filter) => browser.set_filter(filter, awards),
            AwardPress::Pick(n) if browser.selected() != Some(n) => {
                if let Some(pos) = browser.rows.iter().position(|&v| v == n) {
                    browser.select(pos, awards);
                }
            }
            AwardPress::Button(Pad::A) | AwardPress::Pick(_) if browser.selected().is_some() => {
                browser.reader = Some(ScrollHandle::new());
                browser.changed();
            }
            _ => (),
        }
        self.rt.couch.awards = Some(browser);
        cx.notify();
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_awards(&mut self, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        let i = self.index("arc");
        self.sample_players(i, true, cx);
        self.preview_awards();
        self.preview_couch_awards_page(cx);
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_epic_awards(&mut self, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        self.preview_epic_awards(cx);
        self.preview_couch_awards_page(cx);
    }

    #[cfg(feature = "previews")]
    fn preview_couch_awards_page(&mut self, cx: &mut Cx) {
        let P::Awards(i) = self.page else { return };
        self.goto(P::Home);
        self.toggle_couch(cx);
        self.couch_tab(Tab::Library, cx);
        if let Some(pos) = self
            .rt
            .couch
            .rows
            .iter()
            .position(|e| matches!(e, Entry::Game(n, _) if *n == i))
        {
            self.rt.couch.select(pos, false);
        }
        self.open_couch_awards(i, cx);
        if self.snapshot.as_deref() == Some("couch-awards-secret") {
            self.couch_input(Pad::Left, cx);
            self.couch_input(Pad::RT, cx);
        } else {
            self.couch_input(Pad::Down, cx);
            self.couch_input(Pad::Down, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn shelf(a: &mut Launcher, cx: &mut Cx) -> usize {
        let i = a.index("arc");
        a.sample_players(i, true, cx);
        a.games[i].awards = (0..12)
            .map(|n| Award {
                name: format!("Задание {n}"),
                description: if n == 3 {
                    "Описание с кириллицей и латиницей. Example. ".repeat(80)
                } else {
                    String::new()
                },
                earned: n % 3 == 0,
                percent: Some(44.1),
                remote: None,
                image: None,
            })
            .collect();
        a.games[i].trophies = Some((4, 12));
        focus_game(a, i, cx);
        i
    }

    fn focus_game(a: &mut Launcher, i: usize, cx: &mut Cx) {
        a.begin_couch(cx);
        a.couch_tab(Tab::Library, cx);
        let pos =
            a.rt.couch
                .rows
                .iter()
                .position(|row| matches!(row, Entry::Game(n, _) if *n == i))
                .unwrap();
        a.rt.couch.select(pos, false);
    }

    fn browser(a: &Launcher) -> &AwardBrowser {
        a.rt.couch.awards.as_ref().unwrap()
    }

    fn steam_fixture() -> Award {
        Award {
            name: "Только в Steam".into(),
            description: String::new(),
            earned: true,
            image: Some("steam-fixture.jpg".into()),
            remote: None,
            percent: Some(5.),
        }
    }

    #[gpui::test]
    fn epic_only_game_opens_from_menu_and_rejects_replaced_session(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.preview_epic_awards(cx);
            let i = a.index("cyberpunk");
            assert_eq!(a.games[i].steam, 0);
            assert!(a
                .couch_game_sheet(i)
                .choices
                .iter()
                .any(|c| matches!(c.2, Order::Awards(n) if n == i)));
            // Stale Steam storage must have no influence on Epic progress or selection.
            a.games[i].award_account = Some(999);
            a.games[i].awards = vec![steam_fixture()];
            a.games[i].trophies = Some((1, 1));
            focus_game(a, i, cx);
            a.couch_input(Pad::X, cx);
            a.couch_input(Pad::Down, cx);
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_input(Pad::A, cx);
            assert!(browser(a).epic());
            assert_eq!(browser(a).counts, [8, 3, 5]);
            assert_eq!(a.active_trophies(i), Some((3, 8)));
            a.couch_input(Pad::Left, cx);
            a.couch_input(Pad::RT, cx);
            assert_eq!(browser(a).selected(), Some(7));
            assert_eq!(browser(a).focus.as_ref().unwrap().0, "Скрытое достижение");
            a.couch_input(Pad::A, cx);
            let ticket = browser(a).ticket;
            a.rt.egs.generation += 1;
            a.couch_awards_command(ticket, AwardPress::Button(Pad::A), cx);
            assert!(a.rt.couch.awards.is_none() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn dual_store_controller_switch_never_combines_progress_or_carries_focus(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let id = a.games[i].steam;
            a.sample_players(i, false, cx);
            let steam_source = a.games[i].sources[0].clone();
            a.preview_epic_awards(cx);
            a.games[i].steam = id;
            a.games[i].sources.push(steam_source);
            a.games[i].awards = vec![steam_fixture()];
            a.games[i].trophies = Some((1, 1));
            a.rt.accounts.invalidate_owners();
            let launch = a.rt.preferred_owner(&Target::Steam(id));
            focus_game(a, i, cx);
            a.open_couch_awards(i, cx);
            // Steam has cached progress but no connected social session here.
            assert!(browser(a).epic());
            assert_eq!(browser(a).counts, [8, 3, 5]);
            a.couch_input(Pad::Y, cx);
            assert_eq!(browser(a).counts, [1, 1, 0]);
            assert!(!browser(a).epic());
            let old = browser(a).ticket;
            a.couch_input(Pad::Y, cx);
            assert!(browser(a).epic());
            assert_eq!(browser(a).counts, [8, 3, 5]);
            a.couch_awards_command(old, AwardPress::Button(Pad::Y), cx);
            assert!(browser(a).epic());
            a.couch_input(Pad::Right, cx);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::Down, cx);
            assert_eq!(browser(a).selected(), Some(2));
            a.couch_input(Pad::Y, cx);
            assert!(!browser(a).epic());
            assert_eq!(browser(a).counts, [1, 1, 0]);
            assert_eq!(browser(a).filter, 0);
            assert_eq!(browser(a).selected(), Some(0));
            assert_eq!(browser(a).focus.as_ref().unwrap().0, "Только в Steam");
            assert_eq!(a.rt.preferred_owner(&Target::Steam(id)), launch);
            a.couch_input(Pad::Y, cx);
            assert!(browser(a).epic());
            a.games[i]
                .sources
                .retain(|source| source.target.store() == Store::Steam);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.awards.is_none() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn game_menu_filters_on_raw_indices_and_back_restores_the_tile(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = shelf(a, cx);
            let pos = a.rt.couch.index();
            a.couch_input(Pad::X, cx);
            a.couch_input(Pad::Down, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert!(matches!(sheet.choices[sheet.selected].2, Order::Awards(n) if n == i));
            sheet.simulate_paint();
            a.couch_input(Pad::A, cx);
            assert_eq!(browser(a).counts, [12, 4, 8]);
            a.couch_input(Pad::RT, cx);
            assert_eq!(browser(a).selected(), Some(5));
            assert_eq!(browser(a).visible(), &[3, 4, 5, 6, 7]);
            a.couch_input(Pad::Right, cx);
            assert_eq!(browser(a).rows, [0, 3, 6, 9]);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::A, cx);
            assert!(browser(a).reader.is_some());
            a.couch_input(Pad::B, cx);
            assert!(browser(a).reader.is_none());
            assert_eq!(browser(a).selected(), Some(3));
            a.couch_input(Pad::LB, cx);
            assert_eq!(browser(a).selected(), Some(5));
            a.couch_input(Pad::Left, cx);
            assert_eq!(browser(a).rows, [1, 2, 4, 5, 7, 8, 10, 11]);
            a.couch_input(Pad::B, cx);
            assert!(a.rt.couch.active && a.rt.couch.awards.is_none() && a.rt.couch.sheet.is_none());
            assert_eq!(a.rt.couch.index(), pos);
            assert!(matches!(a.rt.couch.focused(), Some(Entry::Game(k,_)) if *k == i));
        });
    }

    #[gpui::test]
    fn changing_player_clears_the_previous_progress_and_rejects_old_controls(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = shelf(a, cx);
            let id = a.games[i].steam;
            let first = a.rt.steam.generation;
            let target = Target::Steam(id);
            a.rt.accounts.chosen = Some((target.clone(), first));
            a.scroll = 72.;
            a.target = 106.;
            a.studio.award_filter = 2;
            a.open_couch_awards(i, cx);
            let old = browser(a).ticket;
            a.couch_input(Pad::Y, cx);
            let second = a.rt.accounts.steam[0].generation;
            assert_eq!(a.award_player(id).unwrap().0, second);
            assert_eq!(a.games[i].award_account, a.rt.accounts.steam[0].id);
            assert!(browser(a).rows.is_empty() && a.games[i].trophies.is_none());
            assert_eq!(a.rt.preferred_owner(&target), Some(first));
            assert_eq!((a.scroll, a.target, a.studio.award_filter), (72., 106., 2));
            a.couch_awards_command(old, AwardPress::Button(Pad::Y), cx);
            assert_eq!(a.award_player(id).unwrap().0, second);
            a.couch_input(Pad::A, cx);
            assert!(browser(a).reader.is_none());
            a.games[i].award_account = a.rt.steam.id;
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.awards.is_none() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn refreshed_rows_track_the_same_achievement_until_hidden_or_signed_out(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = shelf(a, cx);
            a.open_couch_awards(i, cx);
            a.couch_input(Pad::Right, cx);
            a.couch_input(Pad::A, cx);
            a.rt.session += 1;
            a.games[i].awards.swap(0, 9);
            assert!(a.check_couch_awards());
            assert_eq!(browser(a).selected(), Some(9));
            assert!(browser(a).reader.is_some());
            for award in &mut a.games[i].awards {
                award.earned = false;
            }
            assert!(a.check_couch_awards());
            assert!(browser(a).reader.is_none() && browser(a).rows.is_empty());
            a.couch_input(Pad::Left, cx);
            assert_eq!(browser(a).rows.len(), 12);
            let uid = a.games[i].uid.clone();
            a.rt.prefs.hidden.insert(uid.clone());
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.awards.is_none() && a.rt.opened.is_empty());
            a.rt.prefs.hidden.remove(&uid);
            a.open_couch_awards(i, cx);
            a.rt.profile_key += 1;
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.awards.is_none() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn compact_keyboard_reader_scrolls_a_long_description(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let handle = cx.focus_handle();
            window.focus(&handle, cx);
            let mut a = Launcher::new(handle, Instant::now());
            a.rt = runtime::Runtime::preview();
            a.motion = false;
            a
        });
        ui.simulate_resize(size(px(960.), px(600.)));
        app.update(ui, |a, cx| {
            let i = shelf(a, cx);
            a.open_couch_awards(i, cx);
        });
        ui.simulate_keystrokes("right down enter");
        assert!(app.read_with(ui, |a, _| {
            browser(a).selected() == Some(3) && browser(a).reader.is_some()
        }));
        ui.simulate_keystrokes("down");
        assert!(
            app.read_with(ui, |a, _| browser(a).reader.as_ref().unwrap().offset().y
                < px(0.))
        );
        ui.simulate_keystrokes("escape ctrl-f");
        assert!(app.read_with(ui, |a, _| browser(a).reader.is_none()
            && browser(a).selected() == Some(3)
            && a.rt.couch.search.edit.is_none()));
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.rt.couch.active && a.rt.couch.awards.is_none()));
    }
}
