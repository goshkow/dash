use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Source {
    #[default]
    Any,
    Steam,
    Epic,
    Both,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SearchFilters {
    source: Source,
    free: bool,
    unowned: bool,
    alphabetical: bool,
}

struct Hit<'a> {
    index: usize,
    item: &'a library::search::Match,
    game: Option<&'a Game>,
    steam: Option<&'a str>,
    epic: Option<&'a str>,
}

impl SearchFilters {
    #[cfg(feature = "previews")]
    pub(crate) fn both_stores() -> Self {
        Self {
            source: Source::Both,
            alphabetical: true,
            ..Default::default()
        }
    }

    fn accepts(self, hit: &Hit<'_>) -> bool {
        let steam = hit.steam.is_some();
        let epic = hit.epic.is_some();
        let source = match self.source {
            Source::Any => steam || epic,
            Source::Steam => steam,
            Source::Epic => epic,
            Source::Both => steam && epic,
        };
        // A free quote on the other platform cannot qualify a paid listing.
        let free = self.source != Source::Epic && hit.steam == Some("Бесплатно")
            || self.source != Source::Steam && hit.epic == Some("Бесплатно");
        source && (!self.free || free) && (!self.unowned || !hit.game.is_some_and(|g| g.owned))
    }

    fn action(self) -> A {
        A::Ui(Cmd::SearchFilters(self))
    }
}

impl Launcher {
    fn search_hits(&self, filters: SearchFilters) -> (Vec<Hit<'_>>, usize) {
        let mut total = 0;
        // Keep the original result index even when filtering or sorting. The
        // product resolver needs the exact Steam app ID and Epic edition.
        let mut hits = self
            .rt
            .results
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let game = self.search_game(item)?;
                let steam = item
                    .steam
                    .as_ref()
                    .filter(|_| self.region.includes(Store::Steam))
                    .map(|(id, cost)| self.steam_price(*id, Some(cost)));
                let epic = (item.epic && self.region.includes(Store::Epic)).then(|| {
                    self.shop_epic_price(&item.title, &item.epic_slug)
                        .unwrap_or("Уточнить")
                });
                if steam.is_none() && epic.is_none() {
                    return None;
                }
                total += 1;
                Some(Hit {
                    index,
                    item,
                    game,
                    steam,
                    epic,
                })
            })
            .filter(|hit| filters.accepts(hit))
            .collect::<Vec<_>>();
        if filters.alphabetical {
            hits.sort_by_cached_key(|hit| hit.item.title.to_lowercase());
        }
        (hits, total)
    }

    pub(super) fn search_list(&self, mut d: Div, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let dual = self.region.single().is_none();
        let mut f = self.studio.search_filters;
        if !dual {
            f.source = Source::Any;
        }
        let (hits, total) = self.search_hits(f);
        d = d.child(label(
            0.,
            182.,
            w - 126.,
            if total == hits.len() {
                format!("Среди найденных  ·  {total}")
            } else {
                format!("Среди найденных  ·  {} из {total}", hits.len())
            },
            17.,
            BOLD,
            WHITE,
        ));
        if f != SearchFilters::default() {
            d = d.child(btn(
                "search-reset",
                w - 115.,
                165.,
                115.,
                34.,
                "Сбросить",
                "x",
                SearchFilters::default().action(),
                cx,
            ));
        }
        let mut y = 210.;
        let mut x = 0.;
        if dual {
            for (id, name, source, width) in [
                ("all", "Все", Source::Any, 64.),
                ("steam", "Steam", Source::Steam, 84.),
                ("epic", "Epic Games", Source::Epic, 116.),
                ("both", "В обоих", Source::Both, 96.),
            ] {
                d = d.child(chip(
                    format!("search-{id}"),
                    x,
                    y,
                    width,
                    name,
                    f.source == source,
                    SearchFilters { source, ..f }.action(),
                    cx,
                ));
                x += width + 6.;
            }
            if w < x + 24. + 434. {
                x = 0.;
                y += 47.;
            } else {
                x = w - 434.;
            }
        }
        for (id, name, active, width, next) in [
            (
                "free",
                "Бесплатно",
                f.free,
                122.,
                SearchFilters { free: !f.free, ..f },
            ),
            (
                "unowned",
                "Не в библиотеке",
                f.unowned,
                162.,
                SearchFilters {
                    unowned: !f.unowned,
                    ..f
                },
            ),
            (
                "alpha",
                "По алфавиту",
                f.alphabetical,
                138.,
                SearchFilters {
                    alphabetical: !f.alphabetical,
                    ..f
                },
            ),
        ] {
            let control = rect(x, y, width, 37.)
                .rounded(px(10.))
                .bg(rgb(if active { 0x444444 } else { 0x282828 }))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .when(active, |v| v.child(icon("check", 15., WHITE)))
                .child(font(name, 14., MED, if active { WHITE } else { SOFT }));
            d = d.child(
                click(format!("search-{id}"), control, next.action(), cx)
                    .hover(move |v| v.bg(rgb(if active { 0x505050 } else { EDGE }))),
            );
            x += width + 6.;
        }
        y += 55.;
        let data = &self.rt.results;
        let unavailable = match (
            self.region.includes(Store::Steam) && !data.steam_ok,
            self.region.includes(Store::Epic) && !data.epic_ok,
        ) {
            (true, true) => Some("Steam и Epic Games не ответили"),
            (true, false) => Some("Steam не ответил"),
            (false, true) => Some("Epic Games не ответил"),
            _ => None,
        };
        if let Some(message) = unavailable {
            d = d
                .child(label(0., y + 18., w - 132., message, 15., MED, SOFT))
                .child(btn(
                    "search-retry",
                    w - 126.,
                    y,
                    126.,
                    36.,
                    "Повторить",
                    "",
                    A::Ui(Cmd::RetrySearch),
                    cx,
                ));
            y += 52.;
        }
        if hits.is_empty() {
            let message = if total > 0 && f.free {
                "Нет подтверждённых бесплатных предложений."
            } else if total > 0 {
                "Ничего не подходит. Попробуйте снять фильтры."
            } else if unavailable.is_some() {
                "Не удалось получить результаты."
            } else {
                "Игры не найдены. Проверьте название."
            };
            d = d.child(panel(0., y, w, 80., 15.).child(label(
                22.,
                40.,
                w - 44.,
                message,
                16.,
                MED,
                SOFT,
            )));
            return (d, h.max(y + 112.));
        }
        let query = model::normalize(&self.store_query);
        let cols = if w >= 1290. && hits.len() > 1 { 2 } else { 1 };
        let cell = (w + 16.) / cols as f32 - 16.;
        let start = y;
        y += hits.len().div_ceil(cols) as f32 * 114.;
        for (
            slot,
            Hit {
                index: n,
                item,
                game,
                steam,
                epic,
            },
        ) in hits.into_iter().enumerate()
        {
            let y = start + (slot / cols) as f32 * 114.;
            let x = (slot % cols) as f32 * (cell + 16.);
            let w = cell;
            if y + 115. >= self.scroll && y < self.scroll + h + 32. {
                let pic = if w < 800. { 118. } else { 148. };
                let mut row = rect(x, y, w, 100.).rounded(px(15.)).bg(rgb(PANEL));
                let key = if let Some(g) = game.filter(|g| g.key != "custom") {
                    Some(g.key)
                } else if !item.image.is_empty() {
                    Some(art::remote(
                        format!(
                            "store-{}-{}",
                            crate::model::normalize(&item.title),
                            item.image
                        ),
                        [String::new(), item.image.clone(), String::new()],
                    ))
                } else {
                    None
                };
                let image = rect(10., 10., pic, 80.).rounded(px(10.)).bg(rgb(EDGE));
                row = row.child(if let Some(key) = key {
                    image.child(picture(key, Small, pic, 80., 10.))
                } else {
                    image.child(glyph((pic - 26.) / 2., 40., "game", 26., MUTED))
                });
                let left = pic + 28.;
                let space = w - left - 56.;
                let exact = !query.is_empty()
                    && (model::normalize(&item.title) == query
                        || !item.ambiguous
                            && game.is_some_and(|g| g.matches_name(&self.store_query)));
                let badge = if exact {
                    Some(("Точное совпадение", 150.))
                } else if w >= 680. && game.is_some_and(|g| self.public_game(g)) {
                    Some(("В библиотеке", 112.))
                } else {
                    None
                };
                let mut title_width = space;
                if let Some((text, size)) = badge {
                    title_width -= size;
                    row = row.child(label(
                        left + title_width + 8.,
                        35.,
                        size - 8.,
                        text,
                        13.,
                        MED,
                        SOFT,
                    ));
                }
                row = row
                    .child(label(
                        left,
                        35.,
                        title_width,
                        item.title.clone(),
                        17.,
                        BOLD,
                        WHITE,
                    ))
                    .child(self.provider_prices(left, 68., space, item, steam, epic, cx))
                    .child(glyph(w - 38., 50., "right", 20., SOFT));
                d = d.child(
                    self.shop_art_click(
                        format!("result-{n}"),
                        row,
                        A::Ui(Cmd::Product(studio::Product::Search(n))),
                        cx,
                        [10., 10., pic, 80.],
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
            }
        }
        if self.region.includes(Store::Epic) {
            d = d.child(label(
                0.,
                y + 24.,
                w,
                "Каталог Epic по данным Ephellon. Итоговую цену подтверждает магазин.",
                14.,
                REG,
                MUTED,
            ));
        }
        (d, y + 85.)
    }
}

// Keep two store prices legible even with the navigation rail open.
pub(super) fn result_columns(w: f32) -> usize {
    ((w + 16.) / 316.).floor().clamp(2., 4.) as usize
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    Featured,
    Genres,
    Worlds,
    Play,
}

impl Group {
    const ALL: [Self; 4] = [Self::Featured, Self::Genres, Self::Worlds, Self::Play];

    fn of(tag: u32) -> Self {
        match tag {
            0 | 1 | sections::PLAYED.. => Self::Featured,
            1695 | 1742 | 3942 | 1684 => Self::Worlds,
            21978 | 1685 | 4106 | 1741 | 3839 | 4182 => Self::Play,
            _ => Self::Genres,
        }
    }

    fn heading(self) -> &'static str {
        match self {
            Self::Featured => "Подборки",
            Self::Genres => "Жанры",
            Self::Worlds => "Миры и сюжеты",
            Self::Play => "Стиль игры",
        }
    }
}

// Give the large banners first choice of artwork. A sparse catalog can put the
// same game in many lists. Keep all the links, but show its cover only once.
pub(super) fn assign_covers(topics: &mut [Topic], pool: &[CatalogRow]) {
    let mut used = HashSet::new();
    for group in [Group::Featured, Group::Genres, Group::Worlds] {
        for topic in topics.iter_mut().filter(|t| Group::of(t.tag) == group) {
            topic.art = topic
                .items
                .iter()
                .map(|&i| pool[i].offer.cover)
                .find(|&key| !key.is_empty() && used.insert(key));
        }
    }
}

struct Grid {
    group: Group,
    width: f32,
    count: usize,
    columns: usize,
    height: f32,
    gap: f32,
}

impl Grid {
    fn new(group: Group, width: f32, count: usize) -> Self {
        let (minimum, limit, gap) = match group {
            Group::Featured => (268., 3, 16.),
            Group::Genres => (248., 5, 14.),
            Group::Worlds => (310., 4, 14.),
            Group::Play => (248., 4, 12.),
        };
        let mut columns = (((width + gap) / (minimum + gap)).floor() as usize).clamp(1, limit);
        if group == Group::Featured && count == 4 {
            columns = columns.min(2);
        }
        let height = match group {
            Group::Featured => (width * 0.125).round().clamp(108., 158.),
            Group::Genres | Group::Worlds => 76.,
            Group::Play => 44.,
        };
        Self {
            group,
            width,
            count,
            columns,
            height,
            gap,
        }
    }

    fn slot(&self, n: usize) -> (f32, f32, f32) {
        let row = n / self.columns;
        let remaining = self.count - row * self.columns;
        // Five charts are common when one store doesn't have upcoming games.
        // Fill the second line with two equally sized banners in that case.
        let columns = if self.group == Group::Featured && remaining == 2 {
            self.columns.min(2)
        } else {
            self.columns
        };
        let step = (self.width + self.gap) / columns as f32;
        (
            (n % self.columns) as f32 * step,
            row as f32 * (self.height + self.gap),
            step - self.gap,
        )
    }

    fn total(&self) -> f32 {
        self.count.div_ceil(self.columns) as f32 * (self.height + self.gap) - self.gap
    }
}

fn topic_tile(group: Group, topic: &Topic, w: f32, h: f32) -> Div {
    let tile = rect(0., 0., w, h).bg(rgb(PANEL));
    match group {
        Group::Featured => {
            let mut tile = tile.rounded(px(15.)).overflow_hidden();
            if let Some(key) = topic.art {
                tile = tile.child(picture(key, Small, w, h, 15.));
            } else {
                tile = tile.child(glyph(18., 32., "grid", 24., SOFT));
            }
            tile.child(fade(w, h, 0., 0x101010fa, 0x10101015, 0.95).rounded(px(15.)))
                .child(cover_outline(w, h, 15.))
                .child(label(
                    17.,
                    h - 26.,
                    w - 61.,
                    topic.name,
                    if w < 320. { 16. } else { 18. },
                    BOLD,
                    WHITE,
                ))
                .child(glyph(w - 35., h - 26., "right", 20., WHITE))
        }
        Group::Genres | Group::Worlds => {
            let thumb = rect(10., 10., 72., 56.).rounded(px(9.)).bg(rgb(EDGE));
            let thumb = if let Some(key) = topic.art {
                thumb.child(picture(key, Small, 72., 56., 9.))
            } else {
                thumb.child(glyph(25., 28., "game", 22., MUTED))
            };
            tile.rounded(px(14.))
                .child(thumb)
                .child(label(96., h / 2., w - 134., topic.name, 15., MED, WHITE))
                .child(glyph(w - 30., h / 2., "right", 18., MUTED))
        }
        Group::Play => tile
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .child(font(topic.name, 14., MED, BRIGHT)),
    }
}

impl Launcher {
    pub(super) fn topic_groups(
        &self,
        mut d: Div,
        topics: &[Topic],
        w: f32,
        h: f32,
        mut y: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        if topics.is_empty() {
            return (
                d.child(label(0., y, w, "Нет доступных подборок", 16., MED, SOFT)),
                h,
            );
        }
        for group in Group::ALL {
            let entries = topics
                .iter()
                .enumerate()
                .filter(|(_, t)| Group::of(t.tag) == group);
            let count = entries.clone().count();
            if count == 0 {
                continue;
            }
            let grid = Grid::new(group, w, count);
            if y + 20. > self.scroll && y < self.scroll + h + 40. {
                d = d.child(label(0., y, w, group.heading(), 22., BOLD, WHITE));
            }
            y += 33.;
            for (slot, (index, topic)) in entries.enumerate() {
                let (x, offset, width) = grid.slot(slot);
                let top = y + offset;
                if top + grid.height < self.scroll || top > self.scroll + h + 60. {
                    continue;
                }
                let tile = topic_tile(group, topic, width, grid.height)
                    .left(px(x))
                    .top(px(top));
                let button = click(
                    format!("browse-topic-{index}"),
                    tile,
                    A::Ui(Cmd::Explore(Some(topic.tag as usize))),
                    cx,
                );
                d = d.child(if group == Group::Featured {
                    button.hover(|s| s.opacity(0.84))
                } else {
                    button.hover(|s| s.bg(rgb(HOVER)))
                });
            }
            y += grid.total() + 48.;
        }
        (d, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[gpui::test]
    fn search_and_click_agree_on_epic_bundle_licenses_and_privacy(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.preview_storefront();
            let sale = &mut a.rt.shop.as_mut().unwrap().epic_sales[0];
            sale.offer.name = "Orbit".into();
            sale.slug = "orbit-complete/home".into();
            sale.epic_items = vec!["ns:base".into(), "ns:extra".into()];
            sale.steam = None;
            a.rt.results.rows = vec![library::search::Match {
                title: "Orbit".into(),
                epic: true,
                epic_slug: "orbit-complete".into(),
                ..Default::default()
            }];
            a.games.clear();
            let base = library::index(
                &mut a.games,
                0,
                "Orbit",
                Store::Epic,
                "epic:ns:base:win".into(),
            );
            let asset = |name| model::Launch {
                target: model::Target::Epic(format!("ns:{name}:win")),
                bytes: 0,
                dir: Default::default(),
            };
            library::attach(&mut a.games[base], asset("base"));
            let unowned = SearchFilters {
                unowned: true,
                ..Default::default()
            };
            // A saved hidden product may not yet have a local record.
            let bundle_uid = "store:epic-items:ns:base,ns:extra".to_owned();
            a.rt.prefs.hidden.insert(bundle_uid.clone());
            assert_eq!(a.search_hits(unowned).1, 0);
            assert!(a.resolve_product(studio::Product::Search(0)).is_none());
            a.rt.prefs.hidden.remove(&bundle_uid);
            let (hits, total) = a.search_hits(unowned);
            assert_eq!((hits.len(), total), (1, 1));
            assert!(hits[0].game.is_none());
            assert_eq!(a.games.len(), 1);
            let bundle = a.resolve_product(studio::Product::Search(0)).unwrap();
            assert_ne!(base, bundle);
            assert!(!a.games[bundle].owned);
            assert_eq!(a.games[bundle].uid, bundle_uid);

            // Complete ownership wins over both the earlier lookup and an
            // old slug, even when the offer and search use different suffixes.
            library::attach(&mut a.games[base], asset("extra"));
            a.games[base].epic_slug = "orbit-base".into();
            let uid = a.games[base].uid.clone();
            assert!(a.search_hits(unowned).0.is_empty());
            let (hits, _) = a.search_hits(Default::default());
            assert_eq!(hits[0].game.unwrap().uid, uid);
            assert_eq!(a.games[base].epic_slug, "orbit-base");
            a.rt.prefs.private.insert(uid.clone());
            let (hits, total) = a.search_hits(unowned);
            assert_eq!((hits.len(), total), (1, 1));
            assert!(hits[0].game.is_none());
            a.rt.prefs.hidden.insert(uid.clone());
            assert_eq!(a.search_hits(Default::default()).1, 0);
            a.rt.prefs.hidden.remove(&uid);
            a.rt.prefs.private.remove(&uid);
            assert_eq!(a.resolve_product(studio::Product::Search(0)), Some(base));
        });
    }

    #[gpui::test]
    fn search_filters_keep_the_product_index_and_hide_blocked_counts(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.goto(P::Shop);
            a.preview_store_search();
            let hidden = a.index("witcher");
            a.rt.prefs.hidden.insert(a.games[hidden].uid.clone());
            let unowned = a.index("outlast");
            a.games[unowned].owned = false;
            let dual = SearchFilters {
                source: Source::Both,
                alphabetical: true,
                ..Default::default()
            };
            let (hits, total) = a.search_hits(dual);
            assert_eq!(total, 4);
            assert_eq!(hits.iter().map(|h| h.index).collect::<Vec<_>>(), [4, 1]);
            let selected = hits[0].index;
            assert_eq!(a.rt.results.rows[selected].title, "Grand Theft Auto V");
            let combined = SearchFilters {
                unowned: true,
                ..dual
            };
            a.scroll = 184.;
            a.target = 244.;
            a.command(Cmd::SearchFilters(combined), cx);
            assert_eq!((a.scroll, a.target), (0., 0.));
            let (hits, _) = a.search_hits(a.studio.search_filters);
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].index, 1);
            assert_eq!(a.store_query, "The");
            assert_eq!(a.shop_filter, None);
            for w in [540., 680., 841., 842., 1200.] {
                let height = a.browse(w, 360., cx).1;
                a.scroll = 100.;
                assert_eq!(a.browse(w, 360., cx).1, height);
            }
            a.command(Cmd::SearchFilters(Default::default()), cx);
            assert_eq!(a.search_hits(a.studio.search_filters).0.len(), 4);
        });
    }

    #[gpui::test]
    fn free_search_requires_a_live_quote_in_the_selected_store(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.goto(P::Shop);
            a.preview_store_search();
            a.rt.results.rows[0].epic = true;
            let free = SearchFilters {
                free: true,
                ..Default::default()
            };
            let (hits, _) = a.search_hits(free);
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].steam, Some("Бесплатно"));
            assert_eq!(hits[0].epic, Some("Уточнить"));
            let epic = SearchFilters {
                source: Source::Epic,
                ..free
            };
            assert!(a.search_hits(epic).0.is_empty());
            a.rt.shop.as_mut().unwrap().gift_terms.clear();
            assert!(a.search_hits(free).0.is_empty());
            a.region = library::Region::for_store(Store::Epic);
            let (hits, total) = a.search_hits(Default::default());
            assert_eq!(total, 4);
            assert!(hits.iter().all(|h| h.steam.is_none() && h.epic.is_some()));
            a.command(
                Cmd::SearchFilters(SearchFilters {
                    source: Source::Steam,
                    ..free
                }),
                cx,
            );
            assert!(a.browse(540., 360., cx).1 >= 360.);
        });
    }

    #[test]
    fn topic_tiles_and_two_store_prices_fit_at_each_breakpoint() {
        for width in 540..=2200 {
            let w = width as f32;
            let game = (w + 16.) / result_columns(w) as f32 - 16.;
            assert!(game >= 230. - 0.01);
            for group in Group::ALL {
                for count in [1, 2, 4, 5, 6, 13] {
                    let grid = Grid::new(group, w, count);
                    let mut right = 0.;
                    let mut bottom = 0.;
                    for n in 0..count {
                        let (x, y, tile) = grid.slot(n);
                        assert!(x >= 0. && x + tile <= w + 0.01 && tile >= 248. - 0.01);
                        if n > 0 {
                            assert!(x >= right + 11. || y >= bottom + 11.);
                        }
                        right = x + tile;
                        bottom = y + grid.height;
                    }
                    assert!((bottom - grid.total()).abs() < 0.01);
                }
            }
        }
    }

    #[gpui::test]
    fn grouped_search_keeps_unique_art_and_stable_scroll_height(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.goto(P::Shop);
            a.preview_storefront();
            let topics = &a.shop_index(a.rt.shop.as_ref().unwrap()).topics;
            let mut covers = HashSet::new();
            let mut tags = HashSet::new();
            for topic in topics {
                assert!(tags.insert(topic.tag));
                if let Some(key) = topic.art {
                    assert!(covers.insert(key));
                }
            }
            for group in Group::ALL {
                assert!(topics.iter().any(|t| Group::of(t.tag) == group));
            }
            assert!(tags.contains(&122));
            for w in [680., 866., 1390.] {
                a.command(Cmd::Explore(None), cx);
                let height = a.browse(w, 500., cx).1;
                assert!(height > 500.);
                a.scroll = height - 500.;
                assert_eq!(a.browse(w, 500., cx).1, height);
                a.command(Cmd::Explore(Some(122)), cx);
                assert_eq!(a.scroll, 0.);
                assert_ne!(a.browse(w, 500., cx).1, height);
                a.command(Cmd::Explore(None), cx);
                assert_eq!(a.browse(w, 500., cx).1, height);
            }
        });
    }
}
