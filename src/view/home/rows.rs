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
    if len < MIN_CARDS {
        return if len == 2 && w >= 760. { (2, 1) } else { (1, len) };
    }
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
        friends.truncate(cols * rows);
        for card in &friends {
            let (id, title) = card.item().identity();
            excluded.add(id, title);
        }
        let mut releases = Vec::new();
        let mut title = "Новые игры за 30 дней";
        if let Some(page) = page {
            // Only the chart has passed the full-game and review filters.
            // Preserve its ranking within each window, including the fallback.
            for ages in [0..30 * DAY, 30 * DAY..90 * DAY] {
                if releases.len() >= MIN_CARDS {
                    break;
                }
                for rank in &page.chart {
                    let (o, at) = (&rank.offer, rank.released);
                    if o.id == 0
                        || at == 0
                        || at > now
                        || !ages.contains(&(now - at))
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
                    releases.push(Card::Release(o, at));
                    if ages.start != 0 {
                        title = "Новые игры за 90 дней";
                    }
                }
            }
        }
        if !friends.is_empty()
            && !releases.is_empty()
            && friends.len().min(releases.len()) < MIN_CARDS
        {
            let (cols, rows) = grid_size(friends.len() + releases.len(), w);
            releases.truncate((cols * rows).saturating_sub(friends.len()));
            if !releases.is_empty() {
                friends.extend(releases);
                return vec![Row {
                    title: "Игры друзей и новинки",
                    cards: friends,
                }];
            }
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
            // In a short row, put the metadata beside a bounded thumbnail.
            let compact = row.cards.len() < MIN_CARDS;
            let image_w = if compact { (cw * 0.36).min(224.) } else { cw };
            let ph = image_w * 0.52;
            let height = if compact { ph } else { ph + 65. };
            let left = if compact { image_w + 16. } else { 0. };
            let text_w = cw - left;
            let title_y = if compact { ph * 0.5 - 15. } else { ph + 20. };
            let detail_y = title_y + 28.;
            y += 24.;
            d = d.child(label(0., y, w, row.title, 23., BOLD, WHITE));
            y += 36.;
            for (n, entry) in row.cards.into_iter().take(cols * rows).enumerate() {
                let top = y + (n / cols) as f32 * (height + 23.);
                if top > self.scroll + h + 50. || top + height < self.scroll {
                    continue;
                }
                let x = (n % cols) as f32 * (cw + 16.);
                let item = entry.item();
                let (image, action) = match item {
                    Item::Library(i, g) => (
                        self.spotlight_thumbnail(50000 + i as u64, g, image_w, ph, 13.),
                        Cmd::Open(i, [x, top - self.scroll, image_w, ph]),
                    ),
                    Item::Steam(o) => (
                        Self::offer_banner(o, image_w, ph),
                        Cmd::Product(studio::Product::Steam(o.id)),
                    ),
                };
                let mut tile = rect(x, top, cw, height).child(image).child(label(
                    left,
                    title_y,
                    text_w,
                    item.identity().1.to_owned(),
                    16.,
                    MED,
                    WHITE,
                ));
                match entry {
                    Card::Friends(_, people, live) => {
                        let size = if text_w < 230. { 23. } else { 30. };
                        let avatars = size * (1. + (people.len().min(3) - 1) as f32 * 0.72);
                        let text = if live == 0 {
                            format!("За неделю · {}", people.len())
                        } else if live == people.len() {
                            format!("В игре · {live}")
                        } else if text_w - avatars > 160. {
                            format!("В игре {live} · за неделю {}", people.len())
                        } else {
                            format!("В игре {live} из {}", people.len())
                        };
                        tile = tile
                            .child(
                                rect(left, detail_y - size / 2., avatars, size)
                                    .child(self.stack(&people, size)),
                            )
                            .child(label(
                                left + avatars + 8.,
                                detail_y,
                                text_w - avatars - 8.,
                                text,
                                13.,
                                REG,
                                if live > 0 { GREEN } else { SOFT },
                            ));
                    }
                    Card::Release(o, at) => {
                        let text = format!("Релиз {} · {}", network::release_label(at), o.cost);
                        tile = tile.child(label(left, detail_y, text_w, text, 14., REG, SOFT));
                    }
                }
                d = d.child(
                    click(format!("home-row-{section}-{n}"), tile, A::Ui(action), cx)
                        .hover(|s| s.opacity(0.82)),
                );
            }
            y += rows as f32 * (height + 23.);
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
    fn ranked_releases_ignore_editorial_dates_and_keep_chart_order(
        cx: &mut gpui::TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.region = library::Region::test_market("ua");
            a.games = vec![game(1, "Orbit"), game(9, "Hidden")];
            a.rt.contacts.clear();
            a.rt.prefs.private.insert("steam:8".into());
            a.rt.prefs.hidden.insert("steam:9".into());
            let ranked = |id, name: &str, released| network::Ranked {
                offer: offer(id, name),
                date: String::new(),
                released,
            };
            let mut free = offer(51, "Unranked free game");
            free.cost = "Бесплатно".into();
            a.rt.shop = Some(Storefront {
                region: a.region,
                best: vec![offer(50, "Unranked bestseller")],
                sale: vec![offer(2, "Clouds")],
                new: vec![free, offer(52, "Unranked paid game")],
                recommended: vec![offer(53, "Unranked recommendation")],
                release_dates: HashMap::from([(50, NOW), (51, NOW), (52, NOW), (53, NOW), (2, NOW)]),
                ..Default::default()
            });
            assert!(a.activity_shelves(NOW, 1000.).is_empty());
            a.rt.contacts = vec![friend(101, &[("steam:1", NOW)])];
            assert_eq!(ids(&a.activity_shelves(NOW, 1000.)[0]), [1]);
            a.rt.contacts.clear();
            a.rt.shop.as_mut().unwrap().chart = vec![
                ranked(8, "Private", NOW),
                ranked(9, "Hidden", NOW),
                ranked(6, "Old", NOW - 91 * DAY),
                ranked(4, "Later", NOW + 1),
                ranked(7, "Tide", NOW - 70 * DAY),
                ranked(2, "Clouds", NOW - 20 * DAY),
                ranked(3, "Clouds Deluxe Edition", NOW),
                ranked(2, "Duplicate", NOW),
                ranked(1, "Orbit", NOW - DAY),
                ranked(11, "Moon", NOW - 30 * DAY),
            ];
            let rows = a.activity_shelves(NOW, 1000.);
            assert_eq!(rows[0].title, "Новые игры за 90 дней");
            assert_eq!(ids(&rows[0]), [2, 1, 7, 11]);
            a.rt.shop.as_mut().unwrap().chart.push(ranked(5, "Peak", NOW - 1));
            let rows = a.activity_shelves(NOW, 1000.);
            assert_eq!(rows[0].title, "Новые игры за 30 дней");
            assert_eq!(ids(&rows[0]), [2, 1, 5]);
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
            assert_eq!(ids(&a.activity_shelves(NOW, 1000.)[0]), [1]);
            a.rt.contacts.clear();
            assert!(a.activity_shelves(NOW, 1000.).is_empty());
        });
    }

    #[test]
    fn activity_grids_have_only_complete_rows() {
        assert_eq!(grid_size(1, 1200.), (1, 1));
        assert_eq!(grid_size(2, 1200.), (2, 1));
        assert_eq!(grid_size(2, 590.), (1, 2));
        for w in [590., 975., 1500.] {
            for len in 3..=18 {
                let (cols, rows) = grid_size(len, w);
                assert!((3..=4).contains(&cols) && (1..=2).contains(&rows));
                assert!(cols * rows <= len);
            }
        }
    }
}
