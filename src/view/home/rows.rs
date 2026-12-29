use super::*;
use crate::library::network::{self, Offer, Storefront};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

const DAY: u64 = 86_400;
const MIN_CARDS: usize = 3;

#[derive(Clone, Copy)]
enum Item<'a> {
    Library(usize, &'a Game),
    Steam(&'a Offer),
}

impl<'a> Item<'a> {
    fn identity(self) -> (u32, &'a str) {
        match self {
            Self::Library(_, g) => (g.steam, &g.title),
            Self::Steam(o) => (o.id, &o.name),
        }
    }
}

struct Play {
    who: usize,
    // Live presence sorts before dated sessions.
    last: Option<Reverse<u64>>,
}

enum Card<'a> {
    Friends(Item<'a>, Vec<usize>, usize),
    Release(&'a Offer, u64),
}

impl<'a> Card<'a> {
    fn item(&self) -> Item<'a> {
        match self {
            Self::Friends(item, ..) => *item,
            Self::Release(o, _) => Item::Steam(o),
        }
    }
}

#[derive(Default)]
struct Excluded {
    apps: HashSet<u32>,
    titles: HashSet<String>,
}

impl Excluded {
    fn add(&mut self, id: u32, title: &str) {
        if id > 0 {
            self.apps.insert(id);
        }
        self.titles.insert(model::recommendation_key(title));
    }
}

struct Row<'a> {
    title: &'static str,
    cards: Vec<Card<'a>>,
}

fn grid_size(len: usize, w: f32) -> (usize, usize) {
    let columns = if w > 960. && matches!(len, 4 | 5 | 8..) {
        4
    } else {
        3
    };
    (columns, (len / columns).min(2))
}

impl Launcher {
    fn friend_cards<'a>(
        &'a self,
        page: Option<&'a Storefront>,
        excluded: &Excluded,
        now: u64,
    ) -> Vec<Card<'a>> {
        let mut apps = HashMap::<u32, Vec<Play>>::new();
        let mut names = HashMap::<String, Vec<Play>>::new();
        for (who, f) in self.rt.contacts.iter().enumerate() {
            if f.availability == Availability::Private {
                continue;
            }
            if f.playing() && !self.blocked(f.app, &f.game) {
                let play = Play { who, last: None };
                if f.app > 0 {
                    apps.entry(f.app).or_default().push(play);
                } else {
                    names
                        .entry(model::normalize(&f.game))
                        .or_default()
                        .push(play);
                }
            }
            // Lifetime minutes and Steam's two-week total cannot date a session this week.
            for (key, &at) in &f.last_played {
                if at == 0 || at > now || now - at >= 7 * DAY {
                    continue;
                }
                let play = Play {
                    who,
                    last: Some(Reverse(at)),
                };
                if let Some(app) = key.strip_prefix("steam:") {
                    if let Ok(id @ 1..) = app.parse() {
                        apps.entry(id).or_default().push(play);
                    }
                } else if !key.is_empty() {
                    names.entry(key.clone()).or_default().push(play);
                }
            }
        }
        let mut groups = HashMap::<String, (Item, Vec<Play>)>::new();
        // Prefer an existing game page. A friend's Steam game outside the library
        // can still open its exact product if it is in the current regional catalog.
        let library = self
            .games
            .iter()
            .enumerate()
            .map(|(i, g)| Item::Library(i, g));
        let catalog = page
            .into_iter()
            .flat_map(Storefront::editorial)
            .map(Item::Steam);
        for item in library.chain(catalog) {
            if apps.is_empty() && names.is_empty() {
                break;
            }
            let (id, name) = item.identity();
            let mut plays = apps.remove(&id).unwrap_or_default();
            if !names.is_empty() {
                if let Item::Library(_, g) = item {
                    if g.key != "custom" {
                        plays.extend(names.remove(g.key).into_iter().flatten());
                    }
                }
                plays.extend(names.remove(&model::normalize(name)).into_iter().flatten());
            }
            if plays.is_empty() || self.blocked(id, name) || excluded.apps.contains(&id) {
                continue;
            }
            let key = model::recommendation_key(name);
            if key.is_empty() || excluded.titles.contains(&key) {
                continue;
            }
            groups
                .entry(key)
                .or_insert_with(|| (item, Vec::new()))
                .1
                .extend(plays);
        }
        let mut ranked = Vec::new();
        for (key, (item, mut plays)) in groups {
            plays.sort_by_key(|p| p.last);
            let mut seen = HashSet::new();
            plays.retain(|p| {
                let f = &self.rt.contacts[p.who];
                let (store, id) = f
                    .linked_steam
                    .filter(|id| *id != 0)
                    .map_or((f.store, f.id), |id| (Store::Steam, id));
                seen.insert((store, id, (id == 0).then_some(p.who)))
            });
            let live = plays.partition_point(|p| p.last.is_none());
            let latest = plays.get(live).and_then(|p| p.last).map_or(0, |t| t.0);
            let order = (Reverse((plays.len(), live, latest)), key);
            let people = plays.into_iter().map(|p| p.who).collect();
            ranked.push((order, Card::Friends(item, people, live)));
        }
        ranked.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        ranked.into_iter().map(|(_, card)| card).collect()
    }

    fn activity_shelves(&self, now: u64, w: f32) -> Vec<Row<'_>> {
        let page = self
            .rt
            .shop
            .as_ref()
            .filter(|s| s.region == self.region && self.region.includes(Store::Steam));
        let mut excluded = Excluded::default();
        let prefs = &self.rt.prefs;
        if !prefs.private.is_empty() || !prefs.hidden.is_empty() {
            // An uninstalled Steam game can still reappear in the catalog.
            excluded.apps.extend(prefs.private.iter().filter_map(|uid| {
                uid.strip_prefix("steam:")?
                    .parse::<u32>()
                    .ok()
                    .filter(|&id| id > 0)
            }));
            for g in self
                .games
                .iter()
                .filter(|g| prefs.private.contains(&g.uid) || prefs.hidden.contains(&g.uid))
            {
                excluded.add(g.steam, &g.title);
            }
        }
        let mut friends = self.friend_cards(page, &excluded, now);
        let (cols, rows) = grid_size(friends.len(), w);
        friends.truncate((cols * rows).max(MIN_CARDS - 1));
        for card in &friends {
            let (id, title) = card.item().identity();
            excluded.add(id, title);
        }
        let mut releases = Vec::new();
        if let Some(page) = page {
            let window = network::release_window(now);
            let dated = page
                .editorial()
                .filter_map(|o| Some((o, *page.release_dates.get(&o.id)?)));
            let chart = page
                .chart
                .iter()
                .filter(|r| !page.release_dates.contains_key(&r.offer.id))
                .map(|r| (&r.offer, r.released));
            for (o, at) in dated.chain(chart) {
                if o.id == 0
                    || at == 0
                    || !window.contains(&at)
                    || self.blocked(o.id, &o.name)
                    || excluded.apps.contains(&o.id)
                {
                    continue;
                }
                let key = model::recommendation_key(&o.name);
                if key.is_empty() || !excluded.titles.insert(key) {
                    continue;
                }
                excluded.apps.insert(o.id);
                releases.push((o, at));
            }
        }
        releases.sort_by_key(|&(_, at)| Reverse(at));
        let recent = releases.partition_point(|&(_, at)| now - at < 30 * DAY);
        let title = if recent >= MIN_CARDS {
            releases.truncate(recent);
            "Новые игры за 30 дней"
        } else {
            "Новые игры за 3 месяца"
        };
        let mut releases: Vec<_> = releases
            .into_iter()
            .map(|(o, at)| Card::Release(o, at))
            .collect();
        if friends.len() + releases.len() < MIN_CARDS {
            return vec![];
        }
        if !friends.is_empty()
            && !releases.is_empty()
            && friends.len().min(releases.len()) < MIN_CARDS
        {
            let (cols, rows) = grid_size(friends.len() + releases.len(), w);
            let capacity = cols * rows;
            if friends.len() >= MIN_CARDS {
                friends.truncate(capacity - releases.len());
            }
            releases.truncate(capacity - friends.len());
            friends.extend(releases);
            return vec![Row {
                title: "Игры друзей и новинки",
                cards: friends,
            }];
        }
        let mut result = Vec::new();
        if !friends.is_empty() {
            result.push(Row {
                title: "Во что играют ваши друзья",
                cards: friends,
            });
        }
        if !releases.is_empty() {
            result.push(Row {
                title,
                cards: releases,
            });
        }
        result
    }

    pub(super) fn activity_rows(
        &self,
        mut d: Div,
        w: f32,
        h: f32,
        mut y: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        for (section, row) in self
            .activity_shelves(library::now(), w)
            .into_iter()
            .enumerate()
        {
            let (cols, rows) = grid_size(row.cards.len(), w);
            let cw = (w + 16.) / cols as f32 - 16.;
            let ph = cw * 0.52;
            y += 24.;
            d = d.child(label(0., y, w, row.title, 23., BOLD, WHITE));
            y += 36.;
            for (n, entry) in row.cards.into_iter().take(cols * rows).enumerate() {
                let top = y + (n / cols) as f32 * (ph + 88.);
                if top > self.scroll + h + 50. || top + ph + 65. < self.scroll {
                    continue;
                }
                let x = (n % cols) as f32 * (cw + 16.);
                let item = entry.item();
                let (image, action) = match item {
                    Item::Library(i, g) => (
                        self.spotlight_thumbnail(50000 + i as u64, g, cw, ph, 13.),
                        Cmd::Open(i, [x, top - self.scroll, cw, ph]),
                    ),
                    Item::Steam(o) => (
                        Self::offer_banner(o, cw, ph),
                        Cmd::Product(studio::Product::Steam(o.id)),
                    ),
                };
                let mut tile = rect(x, top, cw, ph + 65.).child(image).child(label(
                    0.,
                    ph + 20.,
                    cw,
                    item.identity().1.to_owned(),
                    16.,
                    MED,
                    WHITE,
                ));
                match entry {
                    Card::Friends(_, people, live) => {
                        let size = if cw < 210. { 23. } else { 30. };
                        let avatars = size * (1. + (people.len().min(3) - 1) as f32 * 0.72);
                        let text = if live == 0 {
                            format!("За неделю · {}", people.len())
                        } else if live == people.len() {
                            format!("В игре · {live}")
                        } else if cw - avatars > 160. {
                            format!("В игре {live} · за неделю {}", people.len())
                        } else {
                            format!("В игре {live} из {}", people.len())
                        };
                        tile = tile
                            .child(
                                rect(0., ph + 48. - size / 2., avatars, size)
                                    .child(self.stack(&people, size)),
                            )
                            .child(label(
                                avatars + 8.,
                                ph + 48.,
                                cw - avatars - 8.,
                                text,
                                13.,
                                REG,
                                if live > 0 { GREEN } else { SOFT },
                            ));
                    }
                    Card::Release(o, at) => {
                        let text = format!("Релиз {} · {}", network::release_label(at), o.cost);
                        tile = tile.child(label(0., ph + 48., cw, text, 14., REG, SOFT));
                    }
                }
                d = d.child(
                    click(format!("home-row-{section}-{n}"), tile, A::Ui(action), cx)
                        .hover(|s| s.opacity(0.82)),
                );
            }
            y += rows as f32 * (ph + 88.);
        }
        (d, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    const NOW: u64 = 1_800_000_000;

    fn game(id: u32, title: &str) -> Game {
        let mut game = Game::new("custom", title, Store::Steam, (0, 0), 0, '-', "", None, 0);
        game.steam = id;
        game.uid = format!("steam:{id}");
        game
    }

    fn offer(id: u32, title: &str) -> Offer {
        Offer {
            id,
            name: title.into(),
            cost: "10 €".into(),
            tags: vec![],
            intro: String::new(),
            poster: None,
            epic: false,
            sale: 0,
            cover: "custom",
        }
    }

    fn friend(id: u64, games: &[(&str, u64)]) -> Contact {
        let mut f = crate::runtime::Runtime::preview().contacts.remove(0);
        f.clear_presence();
        f.availability = Availability::Offline;
        f.id = id;
        for &(key, at) in games {
            f.last_played.insert(key.into(), at);
        }
        f
    }

    fn ids(row: &Row<'_>) -> Vec<u32> {
        row.cards.iter().map(|c| c.item().identity().0).collect()
    }

    #[gpui::test]
    fn weekly_popularity_counts_distinct_friends_and_ignores_undated_minutes(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.games = vec![
                game(1, "Orbit"),
                game(2, "Clouds"),
                game(3, "Tide"),
                game(4, "Hidden"),
                game(5, "Private"),
                game(6, "Past"),
                game(7, "Future"),
                game(8, "Lifetime"),
                game(9, "Masked"),
                game(10, "Private Deluxe Edition"),
            ];
            a.rt.prefs.hidden.insert("steam:4".into());
            a.rt.prefs.private.insert("steam:5".into());
            let mut first = friend(
                101,
                &[
                    ("steam:1", NOW - DAY),
                    ("orbit", NOW - DAY),
                    ("steam:2", NOW - 1),
                    ("steam:4", NOW),
                    ("steam:5", NOW),
                    ("steam:6", NOW - 7 * DAY),
                    ("steam:7", NOW + 1),
                    ("steam:10", NOW),
                ],
            );
            first.played.insert("steam:8".into(), 600);
            first.availability = Availability::Online;
            first.app = 2;
            let second = friend(
                102,
                &[("steam:1", NOW - 7 * DAY + 1), ("steam:3", NOW - 30)],
            );
            let mut linked = friend(42, &[("orbit", NOW - DAY)]);
            linked.store = Store::Epic;
            linked.linked_steam = Some(102);
            let mut private = friend(103, &[("steam:9", NOW)]);
            private.availability = Availability::Private;
            a.rt.contacts = vec![first, second, linked, private];
            a.rt.shop = None;
            let rows = a.activity_shelves(NOW, 1200.);
            assert_eq!(rows.len(), 1);
            assert_eq!(ids(&rows[0]), [1, 2, 3]);
            assert!(matches!(&rows[0].cards[0], Card::Friends(_, people, 0) if people.len() == 2));
            assert!(matches!(&rows[0].cards[1], Card::Friends(_, people, 1) if people == &[0]));
        });
    }

    #[gpui::test]
    fn dated_releases_merge_sparse_rows_and_never_fill_with_duplicates(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::test_market("ua");
            a.games = vec![game(1, "Orbit")];
            a.rt.contacts.clear();
            a.rt.prefs.private.insert("steam:8".into());
            a.rt.shop = Some(Storefront {
                region: a.region,
                best: vec![offer(8, "Private")],
                sale: vec![offer(2, "Clouds")],
                new: vec![
                    offer(1, "Orbit"),
                    offer(4, "Later"),
                    offer(5, "Undated"),
                    offer(6, "Old"),
                ],
                release_dates: HashMap::from([
                    (1, NOW - DAY),
                    (2, NOW - 2 * DAY),
                    (3, NOW - 60),
                    (4, NOW + 1),
                    (6, NOW - 100 * DAY),
                    (8, NOW),
                ]),
                recommended: vec![offer(3, "Clouds Deluxe Edition")],
                chart: vec![network::Ranked {
                    offer: offer(2, "Clouds"),
                    date: "".into(),
                    released: NOW - 2 * DAY,
                }],
                ..Default::default()
            });
            assert!(a.activity_shelves(NOW, 1000.).is_empty());
            a.rt.shop.as_mut().unwrap().chart.push(network::Ranked {
                offer: offer(7, "Tide"),
                date: "".into(),
                released: NOW - 30 * DAY,
            });
            let rows = a.activity_shelves(NOW, 1000.);
            assert_eq!(rows[0].title, "Новые игры за 3 месяца");
            assert_eq!(ids(&rows[0]), [1, 2, 7]);
            a.rt.shop.as_mut().unwrap().release_dates.insert(5, NOW - 1);
            let rows = a.activity_shelves(NOW, 1000.);
            assert_eq!(rows[0].title, "Новые игры за 30 дней");
            assert_eq!(ids(&rows[0]), [5, 1, 2]);
            a.rt.contacts = vec![friend(101, &[("steam:1", NOW), ("steam:2", NOW - DAY)])];
            let rows = a.activity_shelves(NOW, 1000.);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].title, "Игры друзей и новинки");
            assert_eq!(ids(&rows[0]), [1, 2, 5, 7]);
            assert!(matches!(
                &rows[0].cards[1],
                Card::Friends(Item::Steam(_), ..)
            ));
            a.region = library::Region::test_market("de");
            assert!(a.activity_shelves(NOW, 1000.).is_empty());
        });
    }

    #[test]
    fn activity_grids_have_only_complete_rows() {
        for w in [590., 975., 1500.] {
            for len in 3..=18 {
                let (cols, rows) = grid_size(len, w);
                assert!((3..=4).contains(&cols) && (1..=2).contains(&rows));
                assert!(cols * rows <= len);
            }
        }
    }
}
