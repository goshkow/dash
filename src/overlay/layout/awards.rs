use super::*;
use crate::view::{award_progress, award_rarity, award_secret, award_unlocked};
mod browser;
mod detail;
mod summary;
#[cfg(feature = "previews")]
pub(in crate::overlay) use browser::preview;
use browser::{Action, Pick};
pub(in crate::overlay) use browser::{Browser, Command};

/// The service used to start the game can differ from the selected player.
#[derive(Clone, PartialEq, Eq)]
struct Source {
    store: Store,
    slot: Option<u64>,
    steam: (u32, Option<u64>, u64),
    epic: Option<(String, String)>,
}

fn player(app: &Launcher, i: usize) -> Option<(Source, String)> {
    let game = app.games.get(i)?;
    let service = if app.epic_awards_selected(i) {
        Store::Epic
    } else if game.steam != 0 || (app.demo && game.store == Store::Steam) {
        Store::Steam
    } else {
        return None;
    };
    let owner = app.active_award_player(i);
    if owner
        .as_ref()
        .is_some_and(|(_, store, _, _)| *store != service)
    {
        return None;
    }
    let source = Source {
        store: service,
        slot: owner.as_ref().map(|p| p.0),
        steam: (game.steam, game.award_account, app.rt.steam.generation),
        epic: app
            .selected_epic_player(i)
            .map(|(p, key)| (p.id.clone(), key.to_owned())),
    };
    let label = match owner {
        Some((_, _, name, _)) if !name.trim().is_empty() => {
            if name.starts_with(&format!("{} · ", service.label())) {
                name
            } else {
                format!("{} · {name}", service.label())
            }
        }
        _ => service.label().to_owned(),
    };
    Some((source, label))
}

#[derive(PartialEq, Eq)]
enum Badge<'a> {
    Secret,
    Steam(&'a std::path::Path),
    Epic(&'a str),
    Sample(usize),
    Trophy,
}

struct Entry<'a> {
    name: &'a str,
    detail: &'a str,
    badge: Badge<'a>,
    fetch_steam: bool,
}

fn entry(a: &Award, store: Store) -> Entry<'_> {
    if award_secret(a) {
        return Entry {
            name: "Скрытое достижение",
            detail: "Условия появятся после открытия",
            badge: Badge::Secret,
            fetch_steam: false,
        };
    }
    let badge = match store {
        Store::Epic => a.remote.as_deref().map(Badge::Epic),
        Store::Steam => a.image.as_deref().map(Badge::Steam),
        Store::Local => None,
    }
    .unwrap_or(Badge::Trophy);
    Entry {
        name: &a.name,
        detail: a.description.trim(),
        badge,
        fetch_steam: store == Store::Steam && a.image.is_none() && a.remote.is_some(),
    }
}

fn visible_entry<'a>(
    award: &'a Award,
    app: &Launcher,
    i: usize,
    n: usize,
    store: Store,
) -> Entry<'a> {
    let mut item = entry(award, store);
    // The sample images follow service order, even after filtering or sorting.
    if app.demo
        && store == Store::Steam
        && app.games[i].key == "arc"
        && n < 8
        && item.badge == Badge::Trophy
        && !item.fetch_steam
    {
        item.badge = Badge::Sample(n);
    }
    item
}

fn badge(item: Badge<'_>, earned: bool, size: f32) -> Div {
    let radius = (size * 0.21).min(14.);
    let tile = row_center(size)
        .rounded(px(radius))
        .bg(rgb(SELECTED))
        .overflow_hidden();
    let image = match item {
        Badge::Secret => return tile.child(icon("lock", size * 0.42).text_color(rgb(DIM))),
        Badge::Steam(path) => Some(img(path.to_owned())),
        Badge::Sample(n) => Some(img(format!("arc/badge{n}.jpg"))),
        Badge::Epic(url) => art::epic_badge(url, size),
        Badge::Trophy => None,
    };
    let fallback = move || {
        row()
            .size_full()
            .justify_center()
            .child(icon("trophy", size * 0.46).text_color(rgb(if earned { STAR } else { DIM })))
            .into_any_element()
    };
    match image {
        Some(image) => tile.when(!earned, |d| d.opacity(0.78)).child(
            art::framed(image, size, size, radius)
                .with_loading(fallback)
                .with_fallback(fallback),
        ),
        None => tile.child(fallback()),
    }
}

fn extra(app: &Launcher, i: usize, n: usize, a: &Award, store: Store) -> Option<String> {
    if award_secret(a) {
        return None;
    }
    let time = if a.earned {
        app.active_award_time(i, n).and_then(award_unlocked)
    } else {
        None
    };
    let detail = time.or_else(|| a.percent.and_then(award_rarity));
    if store == Store::Epic {
        if let Some(xp) = app.epic_xp(i, n) {
            return Some(match detail {
                Some(text) => format!("{xp} XP   ·   {text}"),
                None => format!("{xp} XP"),
            });
        }
    }
    detail
}

fn tile(entry: Entry<'_>, earned: bool, extra: Option<String>) -> Div {
    let caption = if entry.detail.is_empty() {
        if earned {
            "Открыто"
        } else {
            "Закрыто"
        }
    } else {
        entry.detail
    };
    let head = row()
        .w_full()
        .gap(px(6.))
        .child(title(entry.name.to_owned(), 15., WHITE).min_w_0())
        .when(earned, |d| {
            d.child(icon("check", 15.).text_color(rgb(GREEN)))
        });
    row()
        .w_full()
        .h(px(browser::ROW_HEIGHT - 6.))
        .gap(px(11.))
        .px(px(10.))
        .bg(rgb(SURFACE))
        .child(badge(entry.badge, earned, 46.))
        .child(
            column()
                .flex_1()
                .gap(px(1.))
                .child(head)
                .child(small(caption.to_owned()).text_color(rgb(SOFT)))
                .when_some(extra, |d, text| {
                    d.child(
                        title(text, 12., if earned { GREEN } else { DIM })
                            .font_weight(FontWeight::NORMAL),
                    )
                }),
        )
        .child(icon("right", 14.).text_color(rgb(DIM)))
}

impl AwardFilter {
    // Keep service indices intact for unlock dates, XP and icon requests.
    fn rows(self, awards: &[Award]) -> Vec<usize> {
        let mut rows: Vec<_> = (0..awards.len())
            .filter(|&n| match self {
                Self::All => true,
                Self::Locked => !awards[n].earned,
                Self::Earned => awards[n].earned,
            })
            .collect();
        if self == Self::All {
            rows.sort_by_key(|&n| awards[n].earned);
        }
        rows
    }
}

impl Panel {
    fn awards_visible(&self) -> bool {
        if self.workspace.active {
            self.workspace.is_open(workspace::Win::Awards)
        } else {
            self.tab == Tab::Awards
                && !self.reading.open
                && !self.album.open()
                && self.chat.dialog.is_none()
        }
    }

    pub(in crate::overlay) fn award_game(&self, app: &Launcher) -> Option<usize> {
        let i = self.session.game(app)?;
        if !app.demo
            && (!app.visible(&app.games[i])
                || !self.game.visible()
                || !clock::attached(app, &self.session, self.game))
        {
            return None;
        }
        Some(i)
    }

    pub(in crate::overlay) fn awards(
        &mut self,
        app: &Launcher,
        i: usize,
        cx: &Context<Self>,
    ) -> Div {
        const EMPTY: &str = "Список достижений пока недоступен";
        let Some((source, label)) = player(app, i).filter(|_| self.award_game(app) == Some(i))
        else {
            self.achievements = Browser::default();
            return blank("trophy", EMPTY);
        };
        let awards = app.active_awards(i);
        let state = &mut self.achievements;
        state.bind(&source);
        let order = state.rows(awards);
        let cursor = state.reconcile(&order, awards);
        let mut area = column()
            .flex_1()
            .w_full()
            .gap(px(8.))
            .child(summary::header(app, i, source.store, label));
        let status = summary::status(app, i);
        if awards.is_empty() {
            return area.child(blank("trophy", status.unwrap_or(EMPTY)));
        }
        if let Some(message) = status {
            area = area.child(small(message).flex_none());
        }
        if let Some(position) = cursor.filter(|_| state.reading()) {
            return area.child(state.detail(app, i, &order, position, source.store, cx));
        }
        let active = state.filter;
        let mut bar = row().w_full().flex_none().gap(px(6.));
        for (choice, label) in [
            (AwardFilter::All, "Все"),
            (AwardFilter::Locked, "Не получены"),
            (AwardFilter::Earned, "Получены"),
        ] {
            bar = bar.child(
                filter(
                    ("award-filter", choice as usize),
                    label,
                    active == choice,
                    state.intent(Action::Filter(choice)),
                    cx,
                )
                .flex_1()
                .min_w_0(),
            );
        }
        area = area.child(bar).child(state.search(order.len(), cx));
        if order.is_empty() {
            let label = if !state.editor.text.trim().is_empty() {
                "Нет достижений по этому запросу"
            } else if active == AwardFilter::Earned {
                "Пока нет полученных достижений"
            } else {
                "Все достижения из списка получены"
            };
            return area.child(blank("trophy", label));
        }
        let view = cx.entity();
        let id = format!(
            "award-list-{}-{}-{}",
            source.store.icon(),
            source.slot.unwrap_or_default(),
            active as usize,
        );
        let version = state.version;
        area.child(
            uniform_list(id, order.len(), move |range, _, cx| {
                view.update(cx, |panel, cx| {
                    let mut missing = Vec::new();
                    let rows = {
                        let app = panel.owner.read(cx);
                        if !panel.awards_visible()
                            || panel.achievements.version != version
                            || panel.award_game(app) != Some(i)
                            || player(app, i).is_none_or(|(current, _)| current != source)
                        {
                            return Vec::new();
                        }
                        let awards = app.active_awards(i);
                        range
                            .filter_map(|index| {
                                let n = *order.get(index)?;
                                let award = awards.get(n)?;
                                let item = visible_entry(award, app, i, n, source.store);
                                if item.fetch_steam {
                                    missing.push(n);
                                }
                                let pick = Pick::new(n, award);
                                let row =
                                    tile(item, award.earned, extra(app, i, n, award, source.store))
                                        .when(
                                            panel.achievements.selected.as_ref() == Some(&pick),
                                            |el| el.bg(rgb(SELECTED)),
                                        );
                                Some(div().w_full().h(px(browser::ROW_HEIGHT)).child(
                                    button_rounded(
                                        ("read-award", n),
                                        row,
                                        12.,
                                        panel.achievements.intent(Action::Open(pick)),
                                        cx,
                                    ),
                                ))
                            })
                            .collect()
                    };
                    if !missing.is_empty() && !panel.owner.read(cx).demo {
                        panel
                            .owner
                            .update(cx, |app, cx| app.load_award_rows(i, missing, cx));
                    }
                    rows
                })
            })
            .track_scroll(&state.list)
            .min_h_0()
            .flex_1()
            .w_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    fn sample() -> Award {
        Award {
            name: "Обычное достижение".into(),
            description: "Подсказка".into(),
            image: Some("steam-cache.png".into()),
            remote: Some("epic-icon".into()),
            percent: Some(51.5),
            earned: false,
        }
    }

    #[test]
    fn filters_keep_source_indices_and_order_within_each_group() {
        let mut rows = [sample(), sample(), sample(), sample()];
        rows[0].earned = true;
        rows[2].earned = true;
        rows[3].name = "Hidden Achievement".into();
        assert_eq!(AwardFilter::All.rows(&rows), [1, 3, 0, 2]);
        assert_eq!(AwardFilter::Locked.rows(&rows), [1, 3]);
        assert_eq!(AwardFilter::Earned.rows(&rows), [0, 2]);
        assert!(AwardFilter::Earned.rows(&rows[3..]).is_empty());
        assert!(AwardFilter::Locked.rows(&[]).is_empty());
    }

    #[test]
    fn about_highlights_use_the_original_indices_and_prefer_earned_badges() {
        let mut rows: Vec<_> = (0..10).map(|_| sample()).collect();
        rows[2].earned = true;
        rows[9].earned = true;
        assert_eq!(
            summary::highlights(&rows).collect::<Vec<_>>(),
            [2, 9, 0, 1, 3, 4]
        );
        assert_eq!(summary::highlights(&[]).count(), 0);
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn background_awards_keep_their_rows_but_reject_stale_input(cx: &mut gpui::TestAppContext) {
        use crate::overlay::workspace::Win;
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let session = owner.update(cx, |app, _| {
            app.rt = crate::runtime::Runtime::preview();
            app.preview_awards();
            let i = app.index("arc");
            let rows = app.active_awards(i);
            assert!(visible_entry(&rows[4], app, i, 4, Store::Steam).badge == Badge::Sample(4));
            assert!(visible_entry(&rows[7], app, i, 7, Store::Steam).badge == Badge::Secret);
            assert!(visible_entry(&rows[4], app, i, 4, Store::Epic).badge == Badge::Trophy);
            Session {
                profile: app.rt.profile_key,
                uid: app.games[i].uid.clone(),
                store: Store::Steam,
            }
        });
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(1280.), px(720.)));
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.activate(&Intent::OpenWin(Win::Awards), w, cx);
            })
        });
        ui.run_until_parked();
        ui.update(|w, cx| {
            panel.update(cx, |p, cx| {
                let app = p.owner.read(cx);
                let i = p.award_game(app).unwrap();
                let action = p
                    .achievements
                    .intent(Action::Open(Pick::new(4, &app.active_awards(i)[4])));
                p.activate(&Intent::FocusWin(Win::Friends), w, cx);
                assert!(p.tab == Tab::Friends && p.awards_visible());
                p.activate(&action, w, cx);
                assert!(!p.achievements.reading());
                p.activate(&Intent::FocusWin(Win::Awards), w, cx);
                p.activate(&action, w, cx);
                let app = p.owner.read(cx);
                let (mut source, _) = player(app, i).unwrap();
                let rows = app.active_awards(i);
                assert_eq!(p.achievements.reader_index(&source, rows), Some(4));
                source.steam.2 += 1;
                assert_eq!(p.achievements.reader_index(&source, rows), None);
            })
        });
    }

    #[test]
    fn queries_do_not_disclose_locked_secrets_or_mix_service_indices() {
        let mut rows = vec![sample(), sample(), sample()];
        rows[1].name = "Hidden Achievement".into();
        rows[2].earned = true;
        let mut browser = Browser::default();
        browser.editor.replace("  ПоДсКаЗкА  ", 96);
        assert_eq!(browser.rows(&rows), [0, 2]);
        browser.apply(&Action::Filter(AwardFilter::Earned), &rows);
        assert_eq!(browser.rows(&rows), [2]);
        let old = Pick::new(2, &rows[2]);
        rows[2].description.push('!');
        browser.apply(&Action::Open(old), &rows);
        assert!(!browser.reading());
        browser.apply(&Action::Filter(AwardFilter::Locked), &rows);
        browser.editor.select_all();
        browser.editor.replace("скрытое", 96);
        assert_eq!(browser.rows(&rows), [1]);
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn achievement_search_reader_and_back_stay_bound_to_the_current_player(
        cx: &mut gpui::TestAppContext,
    ) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let session = owner.update(cx, |app, _| {
            app.rt = crate::runtime::Runtime::preview();
            app.demo = true;
            let game = &mut app.games[0];
            game.store = Store::Steam;
            game.awards = ["Alpha", "Beta", "Gamma"]
                .map(|name| Award {
                    name: name.into(),
                    image: None,
                    remote: None,
                    ..sample()
                })
                .to_vec();
            Session {
                uid: game.uid.clone(),
                profile: app.rt.profile_key,
                store: Store::Steam,
            }
        });
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        ui.simulate_keystrokes("tab");
        ui.run_until_parked();
        ui.simulate_keystrokes("ctrl-f a down enter");
        let next = panel.read_with(ui, |p, _| {
            assert!(p.achievements.reading());
            assert!(
                p.achievements.selected.as_ref()
                    == Some(&Pick::new(
                        1,
                        &Award {
                            name: "Beta".into(),
                            ..sample()
                        }
                    ))
            );
            p.achievements.intent(Action::Step(1))
        });
        ui.simulate_keystrokes("right escape");
        panel.read_with(ui, |p, _| {
            assert!(!p.achievements.reading());
            assert_eq!(p.achievements.editor.text, "a");
            assert!(
                p.achievements.selected.as_ref()
                    == Some(&Pick::new(
                        2,
                        &Award {
                            name: "Gamma".into(),
                            ..sample()
                        }
                    ))
            );
        });
        ui.simulate_keystrokes("enter");
        owner.update(ui, |app, cx| {
            app.rt.steam.generation += 1;
            cx.notify();
        });
        panel.update(ui, |p, cx| {
            if let Intent::Awards(cmd) = next {
                p.award_command(&cmd, cx);
            }
            cx.notify();
        });
        ui.run_until_parked();
        panel.read_with(ui, |p, _| {
            assert!(!p.achievements.reading() && p.achievements.selected.is_none());
            assert!(p.achievements.editor.text.is_empty());
        });
    }

    #[test]
    fn locked_secrets_never_expose_cached_text_or_artwork() {
        let mut a = sample();
        for name in [
            "Скрытое достижение",
            "Hidden Achievement",
            "Secret Achievement",
        ] {
            a.name = name.into();
            for provider in [Store::Steam, Store::Epic] {
                let item = entry(&a, provider);
                assert_eq!(item.name, "Скрытое достижение");
                assert!(!item.detail.contains("Подсказка"));
                assert!(item.badge == Badge::Secret && !item.fetch_steam);
            }
        }
    }

    #[test]
    fn epic_never_uses_steam_cache_or_requests_a_steam_icon() {
        let mut a = sample();
        assert!(entry(&a, Store::Epic).badge == Badge::Epic("epic-icon"));
        assert!(matches!(entry(&a, Store::Steam).badge, Badge::Steam(_)));
        a.image = None;
        assert!(!entry(&a, Store::Epic).fetch_steam);
        assert!(entry(&a, Store::Steam).fetch_steam);
        a.remote = None;
        assert!(entry(&a, Store::Epic).badge == Badge::Trophy);
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn selected_epic_progress_is_independent_of_the_launch_store(cx: &mut gpui::TestAppContext) {
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let session = owner.update(cx, |app, cx| {
            app.preview_epic_awards(cx);
            let i = app.index("cyberpunk");
            app.games[i].awards = vec![sample()];
            app.games[i].trophies = Some((0, 1));
            Session {
                profile: app.rt.profile_key,
                uid: app.games[i].uid.clone(),
                store: Store::Steam,
            }
        });
        let (panel, ui) =
            cx.add_window_view(|w, cx| Panel::new(owner.clone(), session, Surface::PREVIEW, w, cx));
        ui.simulate_resize(size(px(468.), px(608.)));
        ui.simulate_keystrokes("tab");
        panel.read_with(ui, |p, cx| {
            assert!(p.tab == Tab::Awards);
            let app = p.owner.read(cx);
            let i = p.award_game(app).unwrap();
            let (source, label) = player(app, i).unwrap();
            assert_eq!(source.store, Store::Epic);
            assert_eq!(label, "Epic Games · Mira");
            assert_eq!(app.active_trophies(i), Some((3, 8)));
            assert_eq!(summary::progress(app, i), Some((3, 8)));
            let rows = app.active_awards(i);
            let first = extra(app, i, 0, &rows[0], source.store).unwrap();
            assert!(first.contains("15 XP") && !first.contains("%"));
            let locked = extra(app, i, 3, &rows[3], source.store).unwrap();
            assert!(locked.contains("100 XP") && locked.contains('%'));
            assert!(extra(app, i, 6, &rows[6], source.store).is_none());
            assert!(rows.iter().all(|a| !entry(a, source.store).fetch_steam));
        });
    }
}
