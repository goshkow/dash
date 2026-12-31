//! Personal progress is scoped to an authenticated owner of this game. Only the
//! public, app-wide definitions and icons may enter the on-disk HTTP cache.
use crate::{library::network, model::Award, Cx, Launcher, D, P};
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use steam_cm_protocol::protobuf::CMsgClientGetUserStatsResponse as Stats;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Owner {
    steam: u64,
    generation: u64,
    profile: u64,
}

pub(crate) mod epic;
mod player;
mod shared;
struct Entry {
    account: Owner,
    epoch: u64,
    ticket: u64,
    requested: Instant,
    played: (u64, u32),
    awards: Vec<Award>,
    unlocked: Vec<u32>,
    pending: bool,
}

#[derive(Default)]
struct IconQueue {
    pending: HashSet<(u32, usize, String)>,
    failed: HashMap<String, Instant>,
}

impl IconQueue {
    fn begin(&mut self, id: u32, index: usize, url: &str) -> bool {
        self.pending.len() < 8
            && !self
                .failed
                .get(url)
                .is_some_and(|t| t.elapsed().as_secs() < 90)
            && self.pending.insert((id, index, url.into()))
    }

    fn finish(&mut self, id: u32, index: usize, url: &str, success: bool) {
        self.pending.remove(&(id, index, url.into()));
        if !success {
            if self.failed.len() >= 128 {
                self.failed.retain(|_, t| t.elapsed().as_secs() < 90);
                if self.failed.len() >= 128 {
                    if let Some(old) = self
                        .failed
                        .iter()
                        .min_by_key(|(_, t)| *t)
                        .map(|(key, _)| key.clone())
                    {
                        self.failed.remove(&old);
                    }
                }
            }
            self.failed.insert(url.into(), Instant::now());
        }
    }
}

#[derive(Default)]
pub struct State {
    owner: Option<Owner>,
    session: u64,
    games: HashMap<u32, Entry>,
    counter: u64,
    picked: HashMap<u32, u64>,
    epic: shared::Book,
    icons: std::cell::RefCell<IconQueue>,
}

impl State {
    fn select(&mut self, owner: Option<Owner>, session: u64) -> bool {
        if self.owner != owner {
            self.games.clear();
            self.picked.clear();
            self.owner = owner;
        }
        let rescan = self.session != session;
        self.session = session;
        rescan && !self.games.is_empty()
    }

    fn request(&mut self, id: u32, played: (u64, u32), account: Owner, epoch: u64) -> Option<u64> {
        if self
            .games
            .get(&id)
            .is_some_and(|entry| entry.account != account || entry.epoch != epoch)
        {
            self.games.remove(&id);
        }
        let now = Instant::now();
        let ticket = self.counter.wrapping_add(1);
        if let Some(entry) = self.games.get_mut(&id) {
            let ttl = if entry.awards.is_empty() { 60 } else { 300 };
            if entry.played == played && entry.requested.elapsed().as_secs() < ttl {
                return None;
            }
            entry.requested = now;
            entry.ticket = ticket;
            entry.played = played;
            entry.pending = true;
        } else {
            if self.games.len() >= 32 {
                if let Some((&old, _)) = self.games.iter().min_by_key(|(_, e)| e.requested) {
                    self.games.remove(&old);
                }
            }
            self.games.insert(
                id,
                Entry {
                    account,
                    epoch,
                    ticket,
                    requested: now,
                    played,
                    awards: vec![],
                    unlocked: vec![],
                    pending: true,
                },
            );
        }
        self.counter = ticket;
        Some(ticket)
    }
}

impl Owner {
    fn current(rt: &crate::runtime::Runtime) -> Option<Self> {
        let steam = rt.steam.id?;
        // steam_enabled belongs to the legacy Web API and is false for CM sessions.
        (steam != 0 && steam == rt.user).then_some(Self {
            steam,
            generation: rt.steam.generation,
            profile: rt.profile_key,
        })
    }
}

impl Launcher {
    fn steam_progress_matches(&self, game: &crate::model::Game, owner: Option<Owner>) -> bool {
        match (game.award_account, owner) {
            (None, None) => true, // Local Steam progress without a linked CM profile.
            (saved, Some(owner)) => saved.unwrap_or(self.rt.user) == owner.steam,
            (Some(_), None) => false,
        }
    }

    fn install_awards(&mut self, i: usize) {
        let game = &mut self.games[i];
        let Some(entry) = self.rt.achievements.games.get(&game.steam) else {
            return;
        };
        if entry.awards.is_empty() {
            return;
        }
        if let D::Trophy(index, n) = self.popup {
            if index == i
                && !game
                    .awards
                    .get(n)
                    .zip(entry.awards.get(n))
                    .is_some_and(|(old, new)| old.name == new.name && old.remote == new.remote)
            {
                self.popup = D::None;
            }
        }
        game.award_account = Some(entry.account.steam);
        game.awards.clone_from(&entry.awards);
        game.trophies = Some((
            game.awards.iter().filter(|a| a.earned).count() as u32,
            game.awards.len() as u32,
        ));
    }

    pub(crate) fn refresh_achievements(&mut self, cx: &mut Cx) {
        self.expire_epic_awards();
        if self.demo {
            return;
        }
        let owner = Owner::current(&self.rt);
        if self.rt.achievements.select(owner, self.rt.session) {
            // A library rescan rebuilds Game records, even for an unchanged user.
            for i in 0..self.games.len() {
                let game = &self.games[i];
                if self.rt.achievements.games.contains_key(&game.steam)
                    && self.visible(game)
                    && Some(self.rt.achievements.games[&game.steam].account)
                        == self.award_owner(game.steam)
                    && !self.epic_awards_selected(i)
                {
                    self.install_awards(i);
                }
            }
        }
        match self.page {
            P::Game(i) if !self.on_store_product(i) => self.fetch_game_achievements(i, cx),
            P::Awards(i) => self.fetch_game_achievements(i, cx),
            _ => {}
        }
    }

    pub(crate) fn fetch_game_achievements(&mut self, i: usize, cx: &mut Cx) {
        if self.epic_awards_selected(i) {
            self.fetch_epic_awards(i, cx);
            return;
        }
        let Some(game) = self.games.get(i) else {
            return;
        };
        let id = game.steam;
        if id == 0 || !self.visible(game) {
            return;
        }
        let owner = self.award_owner(id);
        if !self.steam_progress_matches(game, owner) {
            let g = &mut self.games[i];
            g.award_account = owner.map(|o| o.steam);
            g.awards.clear();
            g.trophies = None;
            if matches!(self.popup, D::Trophy(n,_) if n == i) {
                self.popup = D::None;
            }
        }
        let Some(owner) = owner else { return };
        // A player without a live CM connection may have cleared the view
        // without replacing the previous player's still-valid cached rows.
        if self.games[i].awards.is_empty()
            && self
                .rt
                .achievements
                .games
                .get(&id)
                .is_some_and(|e| e.account == owner)
        {
            self.install_awards(i);
        }
        let Some((social, epoch)) = self
            .rt
            .all_steam()
            .find(|s| {
                s.generation == owner.generation && s.id == Some(owner.steam) && s.connected()
            })
            .and_then(|s| Some((s.social.clone()?, s.social_epoch)))
        else {
            return;
        };
        let game = &self.games[i];
        let Some(ticket) = self
            .rt
            .achievements
            .request(id, (game.stamp, game.time), owner, epoch)
        else {
            return;
        };
        let job = cx.background_executor().spawn(async move {
            let stats = social.stats(id).await?;
            if !valid_stats(id, &stats) {
                return None;
            }
            let schema = network::storefront_get(
                "api.steampowered.com",
                &format!("/IPlayerService/GetGameAchievements/v1/?appid={id}&language=russian"),
            )?;
            timed_awards(id, &stats, &schema)
        });
        cx.spawn(async move |weak, cx| {
            let response = job.await;
            let _ = weak.update(cx, |app, cx| {
                let success = response.is_some();
                let Some(i) = app.receive_steam_progress(id, ticket, response) else {
                    return;
                };
                if success && !matches!(app.page, P::Awards(_)) {
                    app.load_award_icons(i, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn receive_steam_progress(
        &mut self,
        id: u32,
        ticket: u64,
        rows: Option<Vec<(u32, Award)>>,
    ) -> Option<usize> {
        let entry = self.rt.achievements.games.get(&id)?;
        if entry.ticket != ticket || !entry.pending {
            return None;
        }
        let Some(i) = self
            .games
            .iter()
            .position(|g| g.steam == id && self.visible(g))
            .filter(|&i| {
                self.award_owner(id) == Some(entry.account)
                    && !self.epic_awards_selected(i)
                    && self.rt.all_steam().any(|s| {
                        s.generation == entry.account.generation && s.social_epoch == entry.epoch
                    })
            })
        else {
            // A discarded response must release its own loading state, never
            // a replacement request made after changing players or reconnecting.
            self.rt.achievements.games.remove(&id);
            return None;
        };
        let entry = self.rt.achievements.games.get_mut(&id)?;
        entry.pending = false;
        if let Some(rows) = rows {
            (entry.unlocked, entry.awards) = rows.into_iter().unzip();
            self.install_awards(i);
        }
        Some(i)
    }

    pub(crate) fn load_award_icons(&self, i: usize, cx: &mut Cx) {
        self.load_award_rows(i, 0..6, cx);
    }

    pub(crate) fn awards_pending(&self, id: u32) -> bool {
        self.rt
            .achievements
            .games
            .get(&id)
            .is_some_and(|entry| entry.pending && Some(entry.account) == self.award_owner(id))
    }

    pub(crate) fn award_time(&self, id: u32, index: usize, award: &Award) -> Option<u32> {
        let state = &self.rt.achievements;
        if !award.earned {
            return None;
        }
        let entry = state.games.get(&id)?;
        if entry.account != self.award_owner(id)? {
            return None;
        }
        let cached = entry.awards.get(index)?;
        if !cached.earned || cached.name != award.name || cached.remote != award.remote {
            return None;
        }
        entry
            .unlocked
            .get(index)
            .copied()
            .filter(|&t| t != 0 && t != u32::MAX)
    }

    pub(crate) fn load_award_rows(
        &self,
        i: usize,
        indices: impl IntoIterator<Item = usize>,
        cx: &mut Cx,
    ) {
        if self.demo || self.epic_awards_selected(i) {
            return;
        }
        let Some(game) = self.games.get(i) else {
            return;
        };
        let (id, session, owner) = (game.steam, self.rt.session, self.award_owner(game.steam));
        if id == 0 {
            return;
        }
        for n in indices {
            let Some(award) = game.awards.get(n) else {
                continue;
            };
            if award.image.is_some() {
                continue;
            }
            let Some(url) = award.remote.clone() else {
                continue;
            };
            if !self.rt.achievements.icons.borrow_mut().begin(id, n, &url) {
                continue;
            }
            let source = url.clone();
            let fetch = cx
                .background_executor()
                .spawn(async move { network::image_cache(&source) });
            cx.spawn(async move |weak, cx| {
                let result = fetch.await;
                let _ = weak.update(cx, |app, cx| {
                    app.rt
                        .achievements
                        .icons
                        .borrow_mut()
                        .finish(id, n, &url, result.is_some());
                    // A newly visible row can now use this slot, even after an error.
                    if matches!(app.page, P::Awards(_)) {
                        cx.notify();
                    }
                    let Some(path) = result else {
                        return;
                    };
                    if app.award_owner(id) != owner
                        || (owner.is_none() && app.rt.session != session)
                    {
                        return;
                    }
                    // Old cached badges and fresh CM results may complete in either order.
                    // A matching index alone is not enough if the unlock order changed.
                    let Some(award) = app
                        .games
                        .iter_mut()
                        .find(|g| g.steam == id)
                        .and_then(|g| g.awards.get_mut(n))
                        .filter(|a| a.remote.as_ref() == Some(&url))
                    else {
                        return;
                    };
                    award.image = Some(path.clone());
                    if let Some(cached) = app
                        .rt
                        .achievements
                        .games
                        .get_mut(&id)
                        .and_then(|e| e.awards.get_mut(n))
                        .filter(|a| a.remote.as_ref() == Some(&url))
                    {
                        cached.image = Some(path);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

fn valid_stats(id: u32, data: &Stats) -> bool {
    data.game_id == Some(id.into())
        && data.eresult == Some(1)
        && (!data.achievement_blocks.is_empty() || !data.stats.is_empty())
}

fn icon(id: u32, filename: &str) -> Option<String> {
    let hash = filename.strip_suffix(".jpg")?;
    (hash.len() == 40 && hash.bytes().all(|c| c.is_ascii_hexdigit())).then(|| {
        format!(
            "https://cdn.akamai.steamstatic.com/steamcommunity/public/images/apps/{id}/{filename}"
        )
    })
}

fn timed_awards(id: u32, data: &Stats, schema: &serde_json::Value) -> Option<Vec<(u32, Award)>> {
    if !valid_stats(id, data) {
        return None;
    }
    let blocks: HashMap<_, _> = data
        .achievement_blocks
        .iter()
        .filter(|b| !b.unlock_time.is_empty())
        .filter_map(|b| Some((b.achievement_id?, &b.unlock_time)))
        .collect();
    let masks: HashMap<_, _> = data
        .stats
        .iter()
        .filter_map(|s| Some((s.stat_id?, s.stat_value?)))
        .collect();
    let mut matched = false;
    let mut found = HashSet::new();
    let mut result = Vec::new();
    for row in schema["response"]["achievements"].as_array()? {
        if row["archived"].as_bool() == Some(true) {
            continue;
        }
        // Steam's internal_key encodes the stat group and bit, not display order.
        let key = u32::try_from(row["internal_key"].as_u64()?).ok()?;
        let (group, bit) = (key >> 8, key & 255);
        if bit >= 32 || !found.insert(key) {
            return None;
        }
        let unlocked = blocks
            .get(&group)
            .and_then(|times| times.get(bit as usize))
            .copied();
        let mask = masks.get(&group);
        matched |= unlocked.is_some() || mask.is_some();
        let time = unlocked.unwrap_or_default();
        let earned = time > 0 || mask.is_some_and(|m| *m & (1_u32 << bit) != 0);
        let hidden = !earned
            && (row["hidden"].as_bool() == Some(true)
                || row["hidden"].as_u64() == Some(1)
                || matches!(row["hidden"].as_str(), Some("true" | "1")));
        let text = |field: &str| row[field].as_str().unwrap_or("").trim();
        let percent = row["player_percent_unlocked"]
            .as_f64()
            .or_else(|| text("player_percent_unlocked").parse().ok())
            .filter(|v| (0.0..=100.0).contains(v));
        let name = match text("localized_name") {
            _ if hidden => "Скрытое достижение",
            "" => text("internal_name"),
            s => s,
        };
        if name.is_empty() {
            return None;
        }
        result.push((
            time,
            Award {
                name: name.into(),
                description: if hidden {
                    String::new()
                } else {
                    text("localized_desc").into()
                },
                percent,
                remote: if hidden {
                    None
                } else if earned {
                    icon(id, text("icon"))
                } else {
                    icon(id, text("icon_gray")).or_else(|| icon(id, text("icon")))
                },
                image: None,
                earned,
            },
        ));
    }
    if !matched {
        return None;
    }
    result.sort_by_key(|(time, a)| std::cmp::Reverse((a.earned, *time)));
    Some(result)
}

#[cfg(test)]
fn awards(id: u32, data: &Stats, schema: &serde_json::Value) -> Option<Vec<Award>> {
    Some(
        timed_awards(id, data, schema)?
            .into_iter()
            .map(|(_, award)| award)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;
    use serde_json::json;
    use steam_cm_protocol::protobuf::c_msg_client_get_user_stats_response::{
        AchievementBlocks, Stats as Counter,
    };

    fn stats() -> Stats {
        Stats {
            game_id: Some(410110),
            eresult: Some(1),
            achievement_blocks: vec![
                AchievementBlocks {
                    achievement_id: Some(8),
                    unlock_time: vec![70, 0],
                },
                AchievementBlocks {
                    achievement_id: Some(1),
                    unlock_time: vec![90, 0],
                },
            ],
            stats: vec![Counter {
                stat_id: Some(8),
                stat_value: Some(3),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn uses_group_and_bit_even_out_of_order_and_hides_spoilers() {
        // The two groups are from Steam public definitions for app 410110.
        let rows = json!({"response":{"achievements":[
            {"internal_key":257, "localized_name":"Секрет","hidden":true, "localized_desc":"Подсказка"},
            {"internal_key":2048, "internal_name":"tasty", "player_percent_unlocked":"120.0"},
            {"internal_key":256, "localized_name":"Введение", "player_percent_unlocked":"87.4",
             "icon":"7975d6e5d790b88f030195e3b1a38e49a5de1c8d.jpg"},
            {"internal_key":2049, "internal_name":"Everything","icon":"../../other.jpg"},
            {"internal_key":2050, "internal_name":"Hit eye", "archived":true}
        ]}});
        let list = awards(410110, &stats(), &rows).unwrap();
        let times = timed_awards(410110, &stats(), &rows).unwrap();
        assert_eq!(
            times.iter().map(|(time, _)| *time).collect::<Vec<_>>(),
            [90, 70, 0, 0]
        );
        assert_eq!(list.len(), 4);
        assert_eq!(list.iter().filter(|a| a.earned).count(), 3);
        assert_eq!(list[0].name, "Введение");
        assert_eq!(list[0].percent, Some(87.4));
        assert!(list[0].remote.as_ref().unwrap().contains("/apps/410110/"));
        assert_eq!(list[1].name, "tasty");
        assert_eq!(list[1].percent, None);
        assert_eq!(list[2].name, "Everything");
        assert_eq!(list[2].remote, None);
        assert!(!list[3].earned);
        assert_eq!(list[3].name, "Скрытое достижение");
        assert!(list[3].description.is_empty());
    }

    #[test]
    fn locked_public_badge_can_use_normal_icon_but_secret_badge_does_not() {
        let rows = json!({"response":{"achievements":[
            {"internal_key":257, "localized_name":"Задача", "icon":"7975d6e5d790b88f030195e3b1a38e49a5de1c8d.jpg"},
            {"internal_key":258, "hidden":1, "icon_gray":"7975d6e5d790b88f030195e3b1a38e49a5de1c8d.jpg",
              "icon":"7975d6e5d790b88f030195e3b1a38e49a5de1c8d.jpg"}
        ]}});
        let list = awards(410110, &stats(), &rows).unwrap();
        assert!(list.iter().all(|a| !a.earned));
        assert!(list[0].remote.is_some());
        assert!(list[1].remote.is_none());
    }

    #[test]
    fn icon_requests_are_bounded_and_failures_do_not_spin() {
        let mut jobs = IconQueue::default();
        assert!(jobs.begin(1, 0, "a"));
        assert!(!jobs.begin(1, 0, "a"));
        for n in 1..8 {
            assert!(jobs.begin(1, n, "b"));
        }
        assert!(!jobs.begin(1, 8, "c"));
        jobs.finish(1, 0, "a", false);
        assert!(!jobs.begin(1, 0, "a"));
        assert!(jobs.begin(1, 8, "c"));
    }

    #[test]
    fn no_progress_invented_when_private_incomplete_or_mismatched() {
        let rows =
            |key| json!({"response":{"achievements":[{"internal_key":key,"internal_name":"x"}]}});
        let mut data = stats();
        assert!(awards(1, &data, &rows(256)).is_none());
        assert!(awards(410110, &data, &rows(512)).is_none());
        assert!(awards(410110, &data, &rows(288)).is_none());
        data.eresult = Some(15);
        assert!(awards(410110, &data, &rows(256)).is_none());
        data.eresult = Some(1);
        data.stats.clear();
        data.achievement_blocks.clear();
        assert!(awards(410110, &data, &rows(256)).is_none());
    }

    #[test]
    fn cm_session_uses_its_own_library_even_with_legacy_api_disabled() {
        let mut rt = crate::runtime::Runtime::default();
        assert!(!rt.steam_enabled);
        rt.user = 10;
        rt.steam.id = Some(10);
        assert!(Owner::current(&rt).is_some());
        rt.steam.id = Some(11);
        assert!(Owner::current(&rt).is_none());
        rt.steam.id = None;
        assert!(Owner::current(&rt).is_none());
    }

    fn steam_rows() -> Option<Vec<(u32, Award)>> {
        Some(vec![(
            123,
            Award {
                name: "Steam badge".into(),
                description: String::new(),
                earned: true,
                remote: None,
                image: None,
                percent: None,
            },
        )])
    }

    #[gpui::test]
    fn hidden_or_reconnected_steam_progress_releases_only_its_request(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("arc");
            let id = a.games[i].steam;
            a.sample_players(i, true, cx);
            let owner = a.award_owner(id).unwrap();
            let request = |a: &mut Launcher| {
                a.rt.achievements
                    .request(id, (0, 0), owner, a.rt.steam.social_epoch)
                    .unwrap()
            };
            let hidden = request(a);
            let uid = a.games[i].uid.clone();
            a.rt.prefs.hidden.insert(uid.clone());
            assert!(a.receive_steam_progress(id, hidden, steam_rows()).is_none());
            a.rt.prefs.hidden.remove(&uid);
            assert!(!a.awards_pending(id));

            let old = request(a);
            a.rt.steam.social_epoch += 1;
            let fresh = request(a);
            assert!(a.receive_steam_progress(id, old, steam_rows()).is_none());
            assert!(a.awards_pending(id));
            a.rt.steam.social_epoch += 1;
            assert!(a.receive_steam_progress(id, fresh, steam_rows()).is_none());
            assert!(!a.awards_pending(id));

            let latest = request(a);
            assert_eq!(a.receive_steam_progress(id, latest, steam_rows()), Some(i));
            assert_eq!(a.active_award_time(i, 0), Some(123));
            let other = a.rt.accounts.steam[0].generation;
            a.rt.achievements.picked.insert(id, other);
            assert!(a.active_awards(i).is_empty() && a.active_trophies(i).is_none());
            a.fetch_game_achievements(i, cx);
            a.rt.achievements.picked.insert(id, owner.generation);
            a.fetch_game_achievements(i, cx);
            assert_eq!(a.active_trophies(i), Some((1, 1)));
            assert_eq!(a.active_awards(i)[0].name, "Steam badge");
        });
    }

    #[gpui::test]
    fn late_steam_reply_does_not_close_an_epic_badge(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let i = a.index("cyberpunk");
            let id = a.games[i].steam;
            a.sample_players(i, false, cx);
            let owner = a.award_owner(id).unwrap();
            let ticket =
                a.rt.achievements
                    .request(id, (0, 0), owner, a.rt.steam.social_epoch)
                    .unwrap();
            let source = a.games[i].sources[0].clone();
            a.preview_epic_awards(cx);
            a.games[i].steam = id;
            a.games[i].sources.push(source);
            a.popup = D::Trophy(i, 0);
            assert!(a.epic_awards_selected(i));
            assert!(a.receive_steam_progress(id, ticket, steam_rows()).is_none());
            assert!(a.popup == D::Trophy(i, 0));
            assert_eq!(a.active_trophies(i), Some((3, 8)));
            assert!(!a.awards_pending(id));
        });
    }

    #[test]
    fn preserve_same_user_on_rescan_but_invalidate_after_switch_or_reconnect() {
        let mut state = State::default();
        let owner = Owner {
            steam: 10,
            generation: 1,
            profile: 20,
        };
        assert!(!state.select(Some(owner), 1));
        assert!(state.request(12, (100, 25), owner, 1).is_some());
        assert!(state.request(12, (100, 25), owner, 1).is_none());
        assert!(state.select(Some(owner), 2));
        assert!(state.request(12, (100, 26), owner, 1).is_some());
        assert!(!state.select(
            Some(Owner {
                generation: 2,
                ..owner
            }),
            2
        ));
        assert!(state.games.is_empty());
        assert!(state.request(12, (100, 26), owner, 1).is_some());
        state.select(
            Some(Owner {
                steam: 11,
                generation: 2,
                ..owner
            }),
            3,
        );
        assert!(state.games.is_empty());
    }
}
