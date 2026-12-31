//! The achievement viewer has its own player selection. It cannot change launch preferences.
use super::{epic, Award};
use crate::{
    accounts::{self, epic::Epic},
    model::{epic_item, Store, Target},
    Cx, Launcher, D,
};
use egs_api::EpicGames;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::Instant,
};

#[derive(Default)]
pub(super) struct Book {
    profile: Option<u64>,
    // Keyed by game UID, never by a guessed Steam counterpart.
    chosen: HashMap<String, u64>,
    entries: HashMap<String, Entry>,
    counter: u64,
}

struct Entry {
    user: String,
    generation: u64,
    app: String,
    session: Option<Weak<EpicGames>>,
    ticket: u64,
    requested: Instant,
    played: (u64, u32),
    rows: Vec<Award>,
    timestamps: Vec<u32>,
    xp: Vec<Option<u32>>,
    progress: Option<(u32, u32)>,
    pending: bool,
    failed: bool,
}
impl Entry {
    fn new(user: &Epic, app: &str, ticket: u64, played: (u64, u32)) -> Self {
        Self {
            user: user.id.clone(),
            generation: user.generation,
            app: app.to_owned(),
            session: user.session.as_ref().map(Arc::downgrade),
            ticket,
            requested: Instant::now(),
            played,
            rows: Vec::new(),
            timestamps: Vec::new(),
            xp: Vec::new(),
            progress: None,
            pending: true,
            failed: false,
        }
    }
    fn matches(&self, user: &Epic, app: &str) -> bool {
        self.user == user.id
            && self.generation == user.generation
            && self.app == app
            && match (&self.session, &user.session) {
                (Some(old), Some(api)) => old.ptr_eq(&Arc::downgrade(api)),
                (None, None) => cfg!(any(test, feature = "previews")),
                _ => false,
            }
    }
    fn apply(&mut self, ticket: u64, result: Option<Vec<epic::Row>>) -> bool {
        if self.ticket != ticket || !self.pending {
            return false;
        }
        self.pending = false;
        self.requested = Instant::now();
        self.rows.clear();
        self.timestamps.clear();
        self.xp.clear();
        self.progress = None;
        self.failed = result.is_none();
        let Some(rows) = result else { return true };
        for mut row in rows {
            if row.secret && !row.award.earned {
                row.award.name = "Скрытое достижение".into();
                row.award.description.clear();
                row.award.image = None;
                row.award.remote = None;
            }
            self.timestamps
                .push(if row.award.earned { row.unlocked } else { 0 });
            self.xp.push(row.xp);
            self.rows.push(row.award);
        }
        let count = self.rows.len() as u32;
        self.progress =
            (count > 0).then(|| (self.rows.iter().filter(|a| a.earned).count() as u32, count));
        true
    }
}

fn owns(user: &Epic, app: &str) -> bool {
    accounts::profiles::epic_id(&user.id)
        && (user.session.is_some() || cfg!(any(test, feature = "previews")))
        && user
            .library
            .as_ref()
            .is_some_and(|lib| lib.id == user.id && lib.games.iter().any(|g| g.app == app))
}

impl Launcher {
    pub(crate) fn epic_player_source(&self, i: usize, slot: Option<u64>) -> Option<(&Epic, &str)> {
        let g = self.games.get(i)?;
        if !self.visible(g) || self.rt.profile_key != self.rt.selected_profile_key() {
            return None;
        }
        let mut fallback = None;
        for source in &g.sources {
            let Target::Epic(app) = &source.target else {
                continue;
            };
            if epic_item(app).is_none() {
                continue;
            }
            for user in self
                .rt
                .all_epic()
                .filter(|u| slot.is_none_or(|s| s == u.generation))
            {
                if !owns(user, app) {
                    continue;
                }
                let pair = (user, app.as_str());
                if slot.is_some()
                    || self.rt.preferred_owner(&source.target) == Some(user.generation)
                {
                    return Some(pair);
                }
                fallback.get_or_insert(pair);
            }
        }
        fallback
    }
    pub(crate) fn has_epic_awards(&self, i: usize) -> bool {
        self.epic_player_source(i, None).is_some()
    }
    pub(crate) fn selected_epic_player(&self, i: usize) -> Option<(&Epic, &str)> {
        let g = self.games.get(i)?;
        if !g
            .sources
            .iter()
            .any(|s| matches!(s.target, Target::Epic(_)))
        {
            return None;
        }
        let book = &self.rt.achievements.epic;
        if book.profile == Some(self.rt.profile_key) {
            if let Some(&slot) = book.chosen.get(&g.uid) {
                if let Some(player) = self.epic_player_source(i, Some(slot)) {
                    return Some(player);
                }
            }
        }
        if g.steam != 0 {
            if let Some(owner) = self.award_owner(g.steam) {
                // Keep an explicit player selection, even while that player reconnects.
                let selected = self.rt.achievements.picked.get(&g.steam) == Some(&owner.generation);
                let ready = self.rt.all_steam().any(|u| {
                    u.generation == owner.generation
                        && u.id == Some(owner.steam)
                        && u.connected()
                        && u.social.is_some()
                });
                if selected || ready {
                    return None;
                }
            }
        }
        self.epic_player_source(i, None)
    }
    pub(crate) fn epic_awards_selected(&self, i: usize) -> bool {
        self.selected_epic_player(i).is_some()
    }
    fn active_epic_entry(&self, i: usize) -> Option<&Entry> {
        let (user, app) = self.selected_epic_player(i)?;
        let book = &self.rt.achievements.epic;
        if book.profile != Some(self.rt.profile_key) {
            return None;
        }
        book.entries
            .get(&self.games[i].uid)
            .filter(|e| e.matches(user, app))
    }
    fn active_steam_progress(&self, i: usize) -> Option<&crate::model::Game> {
        let game = self.games.get(i)?;
        self.steam_progress_matches(game, self.award_owner(game.steam))
            .then_some(game)
    }
    pub(crate) fn active_awards(&self, i: usize) -> &[Award] {
        if self.epic_awards_selected(i) {
            return self.active_epic_entry(i).map_or(&[], |e| e.rows.as_slice());
        }
        self.active_steam_progress(i)
            .map_or(&[], |g| g.awards.as_slice())
    }
    pub(crate) fn active_trophies(&self, i: usize) -> Option<(u32, u32)> {
        if self.epic_awards_selected(i) {
            return self.active_epic_entry(i)?.progress;
        }
        self.active_steam_progress(i)?.trophies
    }
    pub(crate) fn active_award_time(&self, i: usize, n: usize) -> Option<u32> {
        if self.epic_awards_selected(i) {
            return self
                .active_epic_entry(i)?
                .timestamps
                .get(n)
                .copied()
                .filter(|t| *t > 0);
        }
        let g = self.active_steam_progress(i)?;
        self.award_time(g.steam, n, g.awards.get(n)?)
    }
    pub(crate) fn active_awards_pending(&self, i: usize) -> bool {
        if self.epic_awards_selected(i) {
            return self.active_epic_entry(i).is_some_and(|e| e.pending);
        }
        self.games
            .get(i)
            .is_some_and(|g| self.awards_pending(g.steam))
    }
    pub(crate) fn epic_xp(&self, i: usize, n: usize) -> Option<u32> {
        self.active_epic_entry(i)?.xp.get(n).copied().flatten()
    }
    pub(crate) fn epic_xp_total(&self, i: usize) -> Option<(u32, u32)> {
        let entry = self.active_epic_entry(i)?;
        let mut total = 0u32;
        let mut earned = 0u32;
        for (xp, row) in entry.xp.iter().zip(&entry.rows) {
            total = total.checked_add((*xp)?)?;
            if row.earned {
                earned = earned.checked_add((*xp)?)?;
            }
        }
        (total > 0).then_some((earned, total))
    }
    pub(crate) fn active_awards_error(&self, i: usize) -> Option<&'static str> {
        let entry = self.active_epic_entry(i)?;
        if entry.failed {
            return Some("Epic Games не предоставила данные о достижениях");
        }
        if !entry.pending && entry.rows.is_empty() {
            return Some("Для этой игры в Epic Games нет достижений");
        }
        None
    }

    fn progress_slots(&self, i: usize) -> Vec<(u64, Store)> {
        let Some(g) = self.games.get(i) else {
            return vec![];
        };
        let mut choices = Vec::new();
        if self.award_owner(g.steam).is_some() {
            choices.extend(
                self.rt
                    .owners(&Target::Steam(g.steam))
                    .into_iter()
                    .map(|slot| (slot, Store::Steam)),
            );
        }
        if g.sources
            .iter()
            .any(|s| matches!(s.target, Target::Epic(_)))
        {
            for user in self.rt.all_epic() {
                if self.epic_player_source(i, Some(user.generation)).is_some() {
                    choices.push((user.generation, Store::Epic));
                }
            }
        }
        choices
    }
    pub(crate) fn active_award_player(&self, i: usize) -> Option<(u64, Store, String, bool)> {
        let g = self.games.get(i)?;
        if let Some((u, _)) = self.selected_epic_player(i) {
            let name = u.library.as_ref()?.name.trim();
            let name = if name.is_empty() {
                format!("Epic Games · {}", &u.id[u.id.len() - 4..])
            } else {
                name.to_string()
            };
            return Some((
                u.generation,
                Store::Epic,
                name,
                self.progress_slots(i).len() > 1,
            ));
        }
        let owner = self.award_owner(g.steam)?;
        let s = self
            .rt
            .all_steam()
            .find(|u| u.generation == owner.generation)?;
        let name = if s.name.trim().is_empty() {
            format!("Steam · {:04}", owner.steam % 10000)
        } else {
            s.name.clone()
        };
        Some((
            s.generation,
            Store::Steam,
            name,
            self.progress_slots(i).len() > 1,
        ))
    }
    pub(crate) fn cycle_game_player(&mut self, i: usize, current: u64, cx: &mut Cx) -> bool {
        if !self.games.get(i).is_some_and(|g| self.visible(g))
            || self
                .active_award_player(i)
                .is_none_or(|(slot, _, _, _)| slot != current)
        {
            return false;
        }
        let slots = self.progress_slots(i);
        if slots.len() < 2 {
            return false;
        }
        let Some(n) = slots.iter().position(|(s, _)| *s == current) else {
            return false;
        };
        let (slot, store) = slots[(n + 1) % slots.len()];
        let g = &self.games[i];
        let book = &mut self.rt.achievements.epic;
        book.bind(self.rt.profile_key);
        if store == Store::Epic {
            book.chosen.insert(g.uid.clone(), slot);
        } else {
            book.chosen.remove(&g.uid);
            self.rt.achievements.picked.insert(g.steam, slot);
        }
        if matches!(self.popup,D::Trophy(j,_) if i==j) {
            self.popup = D::None
        }
        self.fetch_game_achievements(i, cx);
        true
    }
    pub(super) fn expire_epic_awards(&mut self) {
        let rt = &mut self.rt;
        let book = &mut rt.achievements.epic;
        book.bind(rt.profile_key);
        let selected = std::iter::once(&rt.egs).chain(&rt.accounts.epic);
        book.entries.retain(|uid, e| {
            self.games.iter().any(|g| {
                &g.uid == uid
                    && g.sources
                        .iter()
                        .any(|s| matches!(&s.target, Target::Epic(app) if app == &e.app))
            }) && selected
                .clone()
                .any(|u| e.matches(u, &e.app) && owns(u, &e.app))
        });
        book.chosen.retain(|uid, slot| {
            self.games.iter().any(|g| g.uid == *uid)
                && selected.clone().any(|u| u.generation == *slot)
        });
    }
    pub(super) fn fetch_epic_awards(&mut self, i: usize, cx: &mut Cx) {
        if cfg!(any(test, feature = "previews")) || self.demo {
            return;
        }
        let Some((user, app)) = self.selected_epic_player(i) else {
            return;
        };
        let Some(api) = user.session.clone() else {
            return;
        };
        let Some((sandbox, _)) = app.split_once(':') else {
            return;
        };
        let g = &self.games[i];
        let played = (g.stamp, g.time);
        if self.active_epic_entry(i).is_some_and(|e| {
            e.pending
                || (played == e.played
                    && e.requested.elapsed().as_secs() < if e.failed { 45 } else { 180 })
        }) {
            return;
        }
        let uid = g.uid.clone();
        let sandbox = sandbox.to_string();
        let account = user.id.clone();
        let ticket = self.rt.achievements.epic.counter.wrapping_add(1);
        let entry = Entry::new(user, app, ticket, played);
        let book = &mut self.rt.achievements.epic;
        book.bind(self.rt.profile_key);
        book.counter = ticket;
        if book.entries.len() >= 16 && !book.entries.contains_key(&uid) {
            if let Some(old) = book
                .entries
                .iter()
                .min_by_key(|(_, e)| e.requested)
                .map(|(key, _)| key.clone())
            {
                book.entries.remove(&old);
            }
        }
        if let Some(existing) = book.entries.get_mut(&uid).filter(|e| {
            e.generation == entry.generation
                && e.user == entry.user
                && e.app == entry.app
                && e.session
                    .as_ref()
                    .is_some_and(|old| old.ptr_eq(&Arc::downgrade(&api)))
        }) {
            existing.pending = true;
            existing.failed = false;
            existing.ticket = ticket;
            existing.played = played;
        } else {
            book.entries.insert(uid.clone(), entry);
        }
        let Some(service) = accounts::service() else {
            self.receive_epic_progress(&uid, ticket, None);
            return;
        };
        let job = service.spawn(async move { epic::fetch(&api, &account, &sandbox).await });
        cx.spawn(async move |weak, cx| {
            let rows = job.await.unwrap_or_default();
            let _ = weak.update(cx, |app, cx| {
                if app.receive_epic_progress(&uid, ticket, rows) {
                    cx.notify();
                }
            });
        })
        .detach()
    }
    fn receive_epic_progress(
        &mut self,
        uid: &str,
        ticket: u64,
        rows: Option<Vec<epic::Row>>,
    ) -> bool {
        let Some(i) = self.games.iter().position(|g| g.uid == uid).filter(|&i| {
            self.active_epic_entry(i)
                .is_some_and(|e| e.ticket == ticket && e.pending)
        }) else {
            // A hidden or switched-away title must not be left loading forever.
            let entries = &mut self.rt.achievements.epic.entries;
            if entries
                .get(uid)
                .is_some_and(|e| e.ticket == ticket && e.pending)
            {
                entries.remove(uid);
            }
            return false;
        };
        let Some(entry) = self.rt.achievements.epic.entries.get_mut(uid) else {
            return false;
        };
        if !entry.apply(ticket, rows) {
            return false;
        }
        if matches!(self.popup,D::Trophy(j,_) if j==i) {
            self.popup = D::None
        }
        true
    }
}

impl Book {
    fn bind(&mut self, id: u64) {
        if self.profile != Some(id) {
            self.chosen.clear();
            self.entries.clear();
            self.profile = Some(id);
        }
    }
}

#[cfg(any(test, feature = "previews"))]
impl Launcher {
    pub(crate) fn preview_epic_awards(&mut self, cx: &mut Cx) {
        use accounts::epic::{GameLicense, Library};
        let i = self.index("cyberpunk");
        let g = &mut self.games[i];
        let uid = g.uid.clone();
        let app = "example:cyberpunk:sample";
        g.store = Store::Epic;
        g.owned = true;
        g.sources = vec![crate::model::Launch {
            target: Target::Epic(app.into()),
            dir: Default::default(),
            bytes: 0,
        }];
        g.awards.clear();
        g.trophies = None;
        g.steam = 0;
        let id = "eeeeeeeeeeeeeeeeeeeeeeeeeeee0001";
        let e = &mut self.rt.egs;
        e.id = id.into();
        e.generation = 7001;
        e.library = Some(Arc::new(Library {
            id: id.into(),
            name: "Mira".into(),
            games: vec![GameLicense {
                app: app.into(),
                title: g.title.clone(),
                ..Default::default()
            }],
            ..Default::default()
        }));
        let entry = Entry::new(e, app, 1, (0, 0));
        self.rt.accounts.invalidate_owners();
        self.rt.profile_key = self.rt.selected_profile_key();
        let book = &mut self.rt.achievements.epic;
        book.bind(self.rt.profile_key);
        book.counter = 1;
        book.entries.insert(uid.clone(), entry);
        let rows = [
            ("Шут", "Стать наёмником.", 15),
            ("Отшельник", "Найти Альт Каннингем.", 30),
            ("Автоманьяк", "Купить все доступные автомобили.", 50),
            ("Мир", "Завершить основную сюжетную линию.", 100),
            (
                "Легенда города",
                "Достичь максимального уровня репутации.",
                30,
            ),
            (
                "Путешественник",
                "Открыть все точки быстрого перемещения.",
                30,
            ),
            ("Секрет", "", 15),
            ("Секрет", "", 30),
        ]
        .into_iter()
        .enumerate()
        .map(|(n, (name, hint, xp))| epic::Row {
            award: Award {
                name: name.into(),
                description: hint.into(),
                earned: n < 3,
                remote: None,
                image: None,
                percent: Some([95.1, 56.2, 12.7, 41.6, 20.5, 4.7, 13., 8.][n]),
            },
            xp: Some(xp),
            secret: n >= 6,
            unlocked: 1706700000 + n as u32 * 36000,
        })
        .collect();
        self.receive_epic_progress(&uid, 1, Some(rows));
        self.goto(crate::P::Awards(i));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;
    #[gpui::test]
    fn epic_unlocks_do_not_leak_into_steam_or_a_new_profile(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_epic_awards(cx);
            let i = a.index("cyberpunk");
            assert!(a.epic_awards_selected(i));
            assert_eq!(a.active_trophies(i), Some((3, 8)));
            assert_eq!(a.epic_xp_total(i), Some((95, 300)));
            assert_eq!(a.active_award_time(i, 3), None);
            assert!(a.active_award_time(i, 0).is_some());
            assert_eq!(a.active_awards(i)[6].name, "Скрытое достижение");
            assert!(a.games[i].awards.is_empty() && a.games[i].trophies.is_none());
            let uid = a.games[i].uid.clone();
            a.rt.achievements
                .epic
                .entries
                .get_mut(&uid)
                .unwrap()
                .pending = true;
            a.rt.egs.generation += 1;
            assert!(a.active_awards(i).is_empty());
            assert!(!a.receive_epic_progress(&uid, 1, Some(vec![])));
            a.rt.egs.library = None;
            assert!(!a.has_epic_awards(i));
        });
    }
    #[gpui::test]
    fn epic_game_without_any_steam_match_opens_achievements(cx: &mut gpui::TestAppContext) {
        use crate::{
            studio::{Cmd, Link},
            P,
        };
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_epic_awards(cx);
            let i = a.index("cyberpunk");
            a.goto(P::Game(i));
            assert_eq!(a.stores(i).0, 0);
            a.command(Cmd::Link(0, Link::Achievements), cx);
            assert!(a.page == P::Awards(i));
            assert_eq!(a.active_awards(i).len(), 8);
        })
    }

    #[gpui::test]
    fn denied_epic_refresh_removes_all_old_personal_data(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_epic_awards(cx);
            let i = a.index("cyberpunk");
            let uid = a.games[i].uid.clone();
            a.popup = D::Trophy(i, 0);
            a.rt.achievements
                .epic
                .entries
                .get_mut(&uid)
                .unwrap()
                .pending = true;
            assert!(a.receive_epic_progress(&uid, 1, None));
            assert!(a.active_awards(i).is_empty() && a.active_awards_error(i).is_some());
            assert!(a.active_trophies(i).is_none() && a.epic_xp_total(i).is_none());
            assert!(a.active_award_time(i, 0).is_none() && a.epic_xp(i, 0).is_none());
            assert!(matches!(a.popup, D::None));
        })
    }

    #[gpui::test]
    fn removed_game_cancels_only_its_matching_ticket(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_epic_awards(cx);
            let i = a.index("cyberpunk");
            let uid = std::mem::replace(&mut a.games[i].uid, "removed".into());
            let e = a.rt.achievements.epic.entries.get_mut(&uid).unwrap();
            e.pending = true;
            e.ticket = 2;
            assert!(!a.receive_epic_progress(&uid, 1, None));
            assert!(a.rt.achievements.epic.entries[&uid].pending);
            assert!(!a.receive_epic_progress(&uid, 2, None));
            a.games[i].uid = uid;
            assert!(!a.active_awards_pending(i));
            assert!(a.active_epic_entry(i).is_none());
        })
    }

    #[gpui::test]
    fn dual_store_progress_cycles_without_changing_the_preferred_launcher(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_epic_awards(cx);
            let i = a.index("cyberpunk");
            let source = a.games[i].sources[0].clone();
            a.games[i].steam = 1091500;
            a.sample_players(i, false, cx);
            a.games[i].sources.push(source);
            let steam = a.rt.steam.generation;
            a.expire_epic_awards();
            let launch = a.rt.preferred_owner(&Target::Steam(1091500));
            // Steam has licenses in this fixture but no live CM connection.
            assert_eq!(a.active_award_player(i).unwrap().1, Store::Epic);
            assert!(a.cycle_game_player(i, a.rt.egs.generation, cx));
            assert_eq!(a.active_award_player(i).unwrap().1, Store::Steam);
            assert!(a.cycle_game_player(i, steam, cx));
            assert_eq!(a.active_award_player(i).unwrap().1, Store::Epic);
            assert!(!a.cycle_game_player(i, steam, cx));
            assert!(a.cycle_game_player(i, a.rt.egs.generation, cx));
            assert_eq!(a.active_award_player(i).unwrap().1, Store::Steam);
            assert_eq!(a.rt.preferred_owner(&Target::Steam(1091500)), launch);
        })
    }
}
