use super::motion::{banner_height, mix, smooth};
use super::*;
use crate::steam_data::{achievements, news};
use gpui::StyledImage;

const BAR_OVERLAP: f32 = 52.;
const DOCK_HEIGHT: f32 = 76.;

// Keep saturated artwork subtle on a neutral charcoal background.
fn sidebar_color(accent: u32, amount: f32) -> u32 {
    let channel = |shift: u32| {
        let c = ((accent >> shift) & 255) as f32;
        (28. + (c - 96.) * (0.048 * amount)).round() as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

// The resting page and the animated surface need identical logo bounds even
// when the play bar is partway into its pinned state.
pub(super) struct GameHeader {
    pub dock: f32,
    pub bar_y: f32,
    pub bar_h: f32,
    pub logo: [f32; 4],
}

pub(super) fn game_header(inner: f32, hh: f32, offset: f32) -> GameHeader {
    let natural = hh - BAR_OVERLAP;
    let dock = smooth((offset - natural + 186.) / 183.);
    let bar_y = natural.max(offset);
    let bar_h = mix(92., DOCK_HEIGHT, dock);
    let logo_h = mix(hh * 0.269, 41., dock);
    GameHeader {
        dock,
        bar_y,
        bar_h,
        logo: [
            45. * dock,
            mix(hh * 0.405, bar_y + (bar_h - logo_h) * 0.5, dock),
            mix(inner * 0.43, 125., dock),
            logo_h,
        ],
    }
}

pub(super) fn dock_overlaps_caption(width: f32, height: f32, scroll: f32) -> bool {
    scroll + CAPTION_HEIGHT >= banner_height(width, height) - BAR_OVERLAP
}

impl Launcher {
    pub(super) fn side_back(&self, w: f32, h: f32) -> Div {
        let backdrop_page = self.studio.flight.map_or(self.page, |f| P::Game(f.game));
        let color = match backdrop_page {
            P::Game(i) if self.tint => {
                let g = &self.games[i];
                let key = ArtSource::from_store(self.on_store_product(i)).key(g, Hero);
                let t = if self.studio.flight.is_some() {
                    smooth(self.studio.progress)
                } else {
                    1.
                };
                if key == "custom" {
                    SIDE
                } else {
                    sidebar_color(art::tone(key, g.color), t)
                }
            }
            P::Home if self.tint && !self.games.is_empty() => {
                let g = &self.games[self.current()];
                let key = ArtSource::Library.key(g, Hero);
                if self.public_game(g) && key != "custom" {
                    sidebar_color(art::tone(key, g.color), 0.72)
                } else {
                    SIDE
                }
            }
            _ => SIDE,
        };
        rect(0., 0., w, h).bg(rgb(color))
    }

    // Only the artwork moves. The bottom edge stays attached to the action bar.
    pub(super) fn game_scene(
        &self,
        g: &Game,
        full: f32,
        hh: f32,
        blur: f32,
        edge: f32,
        scroll: f32,
    ) -> Div {
        self.game_scene_with(ArtSource::Original, g, full, hh, blur, edge, scroll)
    }

    pub(super) fn game_scene_with(
        &self,
        source: ArtSource,
        g: &Game,
        full: f32,
        hh: f32,
        blur: f32,
        edge: f32,
        scroll: f32,
    ) -> Div {
        let offset = if self.motion { scroll } else { 0. };
        let zoom = 1. + smooth(offset / (hh * 0.93)) * 0.125;
        let y = offset * 0.47 + hh * (1. - zoom) * 0.45;
        rect(0., 0., full, hh)
            .overflow_hidden()
            .child(
                rect(full * (1. - zoom) / 2., y, full * zoom, hh * zoom).child(backdrop_for(
                    source,
                    g,
                    full * zoom,
                    hh * zoom,
                    0.,
                    blur,
                )),
            )
            .child(
                fade(
                    full,
                    100_f32.min(hh * 0.32),
                    180.,
                    0x05050580,
                    0x05050500,
                    1.,
                )
                .opacity(edge),
            )
            .child(
                art::banner_mask(full + 4., hh + 4.)
                    .absolute()
                    .top(px(-2.))
                    .left(px(-2.))
                    .opacity(edge),
            )
    }

    pub(super) fn details(&self, i: usize, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        if self.on_store_product(i) {
            return self.product_page(i, w, h, cx);
        }
        let g = &self.games[i];
        let (id, epic) = self.stores(i);
        let pad = self.studio.pad;
        let full = w + 2. * pad;
        let hh = banner_height(full, h);
        let offset = self.scroll;
        let progress = smooth(offset / (hh * 0.93));
        let mut d = rect(0., 0., w, h);
        let opening = self.studio.flight.is_some_and(|flight| flight.game == i);
        if !opening {
            d = d.child(
                self.game_scene_with(
                    ArtSource::Library,
                    g,
                    full,
                    hh + self.studio.inset[1],
                    progress * 0.94,
                    1.,
                    offset,
                )
                .top(px(-self.studio.inset[1]))
                .left(px(-pad)),
            );
        }
        // One continuous wash crosses the banner boundary and fades out on both sides.
        if self.tint && ArtSource::Library.key(g, Ambient) != "custom" && offset < hh * 2.35 {
            let spill = (hh * 1.35).min(620.);
            let overlap = spill * 0.39;
            d = d.child(
                rect(-pad, hh - overlap, full, spill + overlap).child(
                    picture(g.library_art(Ambient), Ambient, full, spill + overlap, 0.)
                        .absolute()
                        .top_0()
                        .left_0(),
                ),
            );
        }
        let natural = hh - BAR_OVERLAP;
        let GameHeader {
            dock,
            bar_y,
            bar_h,
            logo: [logo_x, logo_y, logo_w, logo_h],
        } = game_header(w, hh, offset);
        d = d
            .child(
                click(
                    "back",
                    rect(0., 37., 109., 38.)
                        .rounded_full()
                        .bg(rgba(0x111111bf))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .child(icon("back", 18., WHITE))
                        .child(font("Назад", 14., MED, WHITE)),
                    A::Back,
                    cx,
                )
                .hover(|s| s.bg(rgb(HOVER))),
            )
            .child(
                rect(2., hh * 0.715, w - 10., 30.)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .opacity(1. - dock)
                    .child(icon(g.store.icon(), 18., WHITE))
                    .child(font(g.store.label(), 15., MED, WHITE))
                    .when(!g.owned && g.store != Store::Steam && id != 0, |v| {
                        v.child(icon("steam", 18., WHITE))
                            .child(font("Steam", 15., MED, WHITE))
                    })
                    .when(!g.owned && g.store != Store::Epic && epic, |v| {
                        v.child(icon("epic", 18., WHITE))
                            .child(font("Epic Games", 15., MED, WHITE))
                    })
                    .when(g.owned, |el| {
                        let repair = self.damaged_store_copy(g);
                        el.child(font("·", 16., MED, SOFT))
                            .child(icon(
                                if repair {
                                    "info"
                                } else if g.installed() {
                                    "check"
                                } else {
                                    "library"
                                },
                                16.,
                                SOFT,
                            ))
                            .child(font(
                                if let Some(index) = self.transfer_for(g) {
                                    self.rt.installs.label(&self.rt.transfers[index])
                                } else if repair {
                                    "Файл запуска не найден"
                                } else if g.installed() {
                                    "Установлена"
                                } else {
                                    "В библиотеке"
                                },
                                15.,
                                REG,
                                SOFT,
                            ))
                    }),
            );

        let epic_progress = self.epic_awards_selected(i);
        let epic_available = self.has_epic_awards(i);
        let trophies = self.active_trophies(i).filter(|(_, b)| *b > 0);
        let steam = id != 0 && g.owned;
        let awards = epic_available
            || steam && (self.demo || g.trophies.is_some() || self.award_player(g.steam).is_some());
        // Both stores lead to the same product page. Keep one destination per
        // button, with the awards shortcut in the section header when present.
        let actions = [
            (
                steam || epic && g.owned,
                "game-store",
                "Магазин",
                if steam && epic {
                    "bag"
                } else if steam {
                    "steam"
                } else {
                    "epic"
                },
                125.,
                92.,
                A::Ui(Cmd::ProductDetails(i)),
            ),
            (
                steam,
                "steam1",
                "DLC",
                "tag",
                82.,
                56.,
                A::Ui(Cmd::Link(id, Link::Dlc)),
            ),
            (
                steam,
                "steam2",
                "Сообщество",
                "people",
                150.,
                115.,
                A::Ui(Cmd::Link(id, Link::Hub)),
            ),
            (
                steam,
                "steam3",
                "Гайды",
                "library",
                106.,
                71.,
                A::Ui(Cmd::Link(id, Link::Guides)),
            ),
            (
                awards && trophies.is_none(),
                "game-awards",
                "Достижения",
                "trophy",
                151.,
                113.,
                A::Ui(Cmd::Link(id, Link::Achievements)),
            ),
            (
                self.captures_available(i),
                "game-captures",
                "Скриншоты",
                "grid",
                144.,
                110.,
                A::Ui(Cmd::Captures(crate::captures::gallery::Action::Open(i))),
            ),
            (
                self.cloud_available(i),
                "game-cloud",
                "Облако",
                "cloud",
                115.,
                84.,
                A::Ui(Cmd::Cloud(crate::cloud::Action::Open(i))),
            ),
            (
                g.owned,
                "collection",
                "В папку",
                "plus",
                122.,
                102.,
                A::Show(D::Albums(i)),
            ),
        ];
        let visible = actions.into_iter().filter(|a| a.0);
        let required = |compact: bool| {
            visible
                .clone()
                .map(|a| if compact { a.5 + 8. } else { a.4 + 10. })
                .sum::<f32>()
                - if compact { 8. } else { 10. }
        };
        let compact = required(false) > w;
        let wrap = compact && required(true) > w;
        let strip_y = natural + 112.;
        let mut x = 0.;
        let mut line_y = strip_y;
        for (_, key, name, symbol, regular, small, action) in visible {
            let width = if compact { small } else { regular };
            if x > 0. && (x + width > w || wrap && line_y == strip_y && key == "game-awards") {
                x = 0.;
                line_y += 48.;
            }
            let folder = key == "collection";
            d = d.child(btn(
                key,
                if folder { w - width } else { x },
                line_y,
                width,
                40.,
                name,
                if compact && !folder { "" } else { symbol },
                action,
                cx,
            ));
            x += width + if compact { 8. } else { 10. };
        }
        let y = line_y + if x > 0. { 81. } else { 17. };
        let playing: Vec<_> = self.players(g).collect();
        let earlier = self.played_before(g);
        let multi_disk = g.installed() && (self.demo || self.rt.drives.len() > 1);
        let right = trophies.is_some() || !playing.is_empty() || !earlier.is_empty() || multi_disk;
        let stories = news(g.key);
        let live = self.rt.news.get(&id).filter(|v| !v.is_empty());
        let nstories = live.map_or(if self.demo { stories.len() } else { 0 }, Vec::len);
        let mut left_y = y;
        let info = self.rt.info.get(&id);
        let pending = self.rt.pending_news.contains(&id);
        let mut specs = Vec::new();
        if let Some(info) = info {
            for (ic, value) in [
                ("tag", &info.genres),
                ("game", &info.studio),
                ("calendar", &info.released),
            ] {
                if !value.is_empty() {
                    specs.push((ic, value.clone()));
                }
            }
        }
        if g.available(Some(Store::Local), false) {
            if let Some(p) = self.rt.prefs.played.get(&g.uid).filter(|p| p.sessions > 0) {
                let elapsed = |sec: u64| {
                    if sec < 60 {
                        format!("{sec} сек")
                    } else {
                        duration((sec / 60) as u32)
                    }
                };
                specs.push(("game", format!("Сеансов в DASH  ·  {}", p.sessions)));
                specs.push(("clock", format!("Последний  ·  {}", elapsed(p.latest))));
                specs.push(("clock", format!("Рекорд  ·  {}", elapsed(p.longest))));
                specs.push((
                    "calendar",
                    format!(
                        "Дней в игре за 14 дней  ·  {}",
                        p.days
                            .keys()
                            .filter(|d| d.saturating_add(14) > library::now() / 86400)
                            .count()
                    ),
                ));
            }
        }
        let transfer = self.active_transfer(g);
        if g.recent > 0 && (!g.owned || transfer.is_some()) {
            specs.push(("clock", format!("{} за две недели", duration(g.recent))));
        }
        if g.installed() && !multi_disk && g.gb > 0 {
            specs.push(("disk", format!("{} ГБ на диске", g.gb)));
        }
        let description = info
            .map(|data| data.description.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.rt
                    .shop
                    .as_ref()?
                    .listings()
                    .find(|o| o.id == id)
                    .map(|o| o.intro.as_str())
            })
            .unwrap_or_default();
        let about_game = !description.is_empty() || !specs.is_empty();
        let split = right && (about_game || nstories > 0 || pending);
        let rw = if split {
            (w * 0.36).clamp(312., 484.)
        } else {
            w
        };
        let lw = if split { w - rw - 24. } else { w };
        if about_game {
            let columns = if lw > 900. {
                3
            } else if lw > 520. {
                2
            } else {
                1
            };
            let text_h = if description.is_empty() {
                0.
            } else {
                let lines = (description.chars().count() as f32 * 8.2 / (lw - 40.))
                    .ceil()
                    .clamp(2., 6.);
                lines * 21. + 15.
            };
            let panel_h = text_h
                + specs.len().div_ceil(columns) as f32 * 32.
                + if specs.is_empty() { 17. } else { 32. };
            let mut about = rect(0., left_y + 31., lw, panel_h)
                .rounded(px(15.))
                .bg(rgba(0xffffff0c));
            if !description.is_empty() {
                about = about.child(
                    rect(19., 16., lw - 38., text_h - 9.)
                        .text_size(px(15.))
                        .line_height(px(21.))
                        .text_color(rgb(SOFT))
                        .overflow_hidden()
                        .child(display_text(description.to_string())),
                );
            }
            let col = (lw - 32.) / columns as f32;
            for (k, (ic, value)) in specs.into_iter().enumerate() {
                let x = 18. + (k % columns) as f32 * col;
                let sy = 32. + text_h + (k / columns) as f32 * 32.;
                about = about.child(glyph(x, sy, ic, 17., MUTED)).child(label(
                    x + 25.,
                    sy,
                    col - 32.,
                    value,
                    14.,
                    MED,
                    WHITE,
                ));
            }
            d = d
                .child(label(0., left_y, lw, "Об игре", 22., BOLD, WHITE))
                .child(about);
            left_y += panel_h + 72.;
        }
        if nstories > 0 {
            d = d.child(label(0., left_y, lw, "Новости игры", 22., BOLD, WHITE));
            left_y += 33.;
        } else if pending {
            d = d.child(self.loading_rows(0., left_y, lw, 2));
            left_y += 180.;
        }
        for n in 0..nstories {
            let (title, date, action) = if let Some(items) = live {
                let item = &items[n];
                (
                    item.title.as_str(),
                    item.date.as_str(),
                    A::Ui(Cmd::External(Route::Article(id, n))),
                )
            } else {
                let (name, date, gid) = stories[n];
                (name, date, A::Ui(Cmd::Link(id, Link::News(gid))))
            };
            let aw = (lw * 0.345).min(304.);
            let ah = (aw * 0.5625).max(108.);
            let rowh = ah + 30.;
            let line = if lw > 670. { 24. } else { 20. };
            let has_image = ["png", "jpg", "jpeg"]
                .iter()
                .any(|e| art::Files::get(&format!("{}/news{n}.{e}", g.key)).is_some());
            let pic = if let Some(path) = live.and_then(|items| items[n].image.clone()) {
                art::framed(img(path), aw, ah, 11.)
            } else if has_image && stories.get(n).is_some_and(|s| s.0 == title) {
                picture(g.key, News(n as u8), aw, ah, 11.)
            } else {
                picture(g.library_art(Small), Small, aw, ah, 11.)
            };
            let subtitle = steam_data::summary(g.key, n).filter(|_| {
                stories.get(n).is_some_and(|s| s.0 == title) && ah >= 154. && lw >= 740.
            });
            let article = rect(0., left_y, lw, rowh)
                .overflow_hidden()
                .rounded(px(16.))
                .bg(rgba(0x242424e8))
                .child(rect(15., 15., aw, ah).overflow_hidden().child(pic))
                .child(label(aw + 36., 31., lw - aw - 53., date, 13.5, REG, MUTED))
                .child(
                    rect(
                        aw + 36.,
                        49.,
                        lw - aw - 59.,
                        if subtitle.is_some() { 49. } else { rowh - 84. },
                    )
                    .overflow_hidden()
                    .text_size(px(if lw > 670. { 19. } else { 16. }))
                    .line_height(px(line))
                    .line_clamp(if subtitle.is_some() {
                        2
                    } else {
                        ((rowh - 84.) / line) as usize
                    })
                    .font_weight(MED)
                    .child(display_text(title.to_string())),
                )
                .when_some(subtitle, |e, summary| {
                    e.child(
                        rect(aw + 36., 102., lw - aw - 59., rowh - 140.)
                            .overflow_hidden()
                            .text_color(rgb(MUTED))
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .line_clamp(((rowh - 140.) / 20.) as usize)
                            .child(display_text(summary)),
                    )
                })
                .child(label(
                    aw + 36.,
                    rowh - 23.,
                    lw - aw - 54.,
                    "Читать в Steam",
                    13.,
                    MED,
                    SOFT,
                ));
            d = d.child(
                anchored_click(
                    format!("story{n}"),
                    article,
                    action,
                    cx,
                    Some([15., 15., aw, ah]),
                )
                .hover(|v| v.bg(rgb(0x313131))),
            );
            left_y += rowh + 14.;
        }
        let mut ry = y;
        let x = w - rw;
        let badges = achievements(g.key);
        let active = self.active_awards(i);
        let count = if self.demo && !epic_progress {
            badges.len()
        } else {
            active.len()
        };
        if let Some((a, b)) = trophies {
            let heading = rect(x, ry - 20., rw, 40.).child(label(
                0.,
                20.,
                rw - 30.,
                "Достижения",
                22.,
                BOLD,
                WHITE,
            ));
            d = if id != 0 || epic_available {
                d.child(
                    click(
                        "all-trophies",
                        heading.child(glyph(rw - 20., 20., "right", 18., SOFT)),
                        A::Ui(Cmd::Link(id, Link::Achievements)),
                        cx,
                    )
                    .hover(|v| v.opacity(0.78)),
                )
            } else {
                d.child(heading)
            };
            ry += 33.;
            let pc = (a as f32 / b as f32).min(1.);
            let side_by_side = rw >= 760. && count > 0;
            let badge_size = ((rw - 80.) / 6.).min(58.);
            let badge_x = if side_by_side {
                rw - 12. - (badge_size + 8.) * count.min(6) as f32
            } else {
                20.
            };
            let bar_end = if side_by_side {
                badge_x - 30.
            } else {
                rw - 20.
            };
            let show_name = count > 0 && !active.first().is_some_and(awards::secret);
            let reward_h = if side_by_side {
                104.
            } else if count == 0 {
                80.
            } else {
                98. + badge_size + if show_name { 31. } else { 0. }
            };
            let mut rewards = rect(x, ry, rw, reward_h)
                .bg(rgba(0x242424e8))
                .rounded(px(16.))
                .child(label(
                    20.,
                    27.,
                    bar_end - 91.,
                    self.active_award_player(i)
                        .filter(|(_, store, _, multiple)| *store == Store::Epic || *multiple)
                        .map_or_else(
                            || format!("Открыто {a} из {b}"),
                            |(_, _, name, _)| format!("{a} из {b}  ·  {name}"),
                        ),
                    16.,
                    MED,
                    WHITE,
                ))
                .child(
                    label(
                        bar_end - 60.,
                        27.,
                        60.,
                        format!("{:.0}%", pc * 100.),
                        16.,
                        BOLD,
                        SOFT,
                    )
                    .text_align(TextAlign::Right),
                )
                .child(
                    rect(20., 52., bar_end - 20., 6.)
                        .rounded_full()
                        .bg(rgb(0x494949)),
                )
                .child(
                    rect(20., 52., (bar_end - 20.) * pc, 6.)
                        .rounded_full()
                        .bg(rgb(0x9dcdfa)),
                );
            for n in 0..count.min(6) {
                let mut badge = rect(
                    badge_x + (badge_size + 8.) * n as f32,
                    if side_by_side { 23. } else { 78. },
                    badge_size,
                    badge_size,
                )
                .rounded(px(9.))
                .bg(rgb(HOVER));
                let (name, earned) = if self.demo && !epic_progress {
                    badge = badge.child(
                        img(format!("{}/badge{n}.jpg", g.key))
                            .size(px(badge_size))
                            .object_fit(ObjectFit::Cover)
                            .rounded(px(9.)),
                    );
                    (badges[n], n < 4)
                } else {
                    let a = &active[n];
                    badge = if awards::secret(a) {
                        badge.child(glyph(
                            badge_size * 0.5 - 10.,
                            badge_size * 0.5,
                            "lock",
                            20.,
                            MUTED,
                        ))
                    } else if let Some(image) = a
                        .remote
                        .as_deref()
                        .filter(|_| epic_progress)
                        .and_then(|url| art::epic_badge(url, badge_size))
                    {
                        badge.child(image)
                    } else if let Some(file) = &a.image {
                        badge.child(art::framed(img(file.clone()), badge_size, badge_size, 9.))
                    } else {
                        badge
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("trophy", 23., MUTED))
                    };
                    (a.name.as_str(), a.earned)
                };
                if !earned {
                    badge = badge.opacity(0.55);
                }
                rewards = if active.get(n).is_some_and(awards::secret) {
                    rewards.child(badge)
                } else {
                    rewards.child(
                        click(format!("badge{n}"), badge, A::Show(D::Trophy(i, n)), cx)
                            .hover(|v| v.opacity(0.76)),
                    )
                };
                if n == 0 && show_name {
                    rewards = rewards.child(label(
                        20.,
                        reward_h - 26.,
                        bar_end - 20.,
                        format!(
                            "{}  ·  {name}",
                            if earned {
                                "Получено"
                            } else {
                                "Не получено"
                            }
                        ),
                        14.,
                        REG,
                        SOFT,
                    ));
                }
            }
            d = d.child(rewards);
            ry += reward_h + 40.;
        }
        if !playing.is_empty() {
            d = d.child(label(
                x,
                ry,
                rw,
                format!("Сейчас играют  ·  {}", playing.len()),
                21.,
                BOLD,
                WHITE,
            ));
            ry += 31.;
            for player in playing {
                let contact = &self.rt.contacts[player];
                let info = if contact.detail.is_empty() {
                    contact.store.label().to_string()
                } else {
                    contact.detail.clone()
                };
                let row = rect(x, ry, rw, 66.)
                    .rounded(px(13.))
                    .bg(rgba(0xffffff0d))
                    .child(rect(14., 12., 42., 42.).child(self.avatar(player, 42., true)))
                    .child(label(
                        70.,
                        23.,
                        rw - 125.,
                        contact.name.clone(),
                        15.5,
                        MED,
                        WHITE,
                    ))
                    .child(label(70., 45., rw - 125., info, 13.5, REG, GREEN))
                    .child(glyph(rw - 41., 33., contact.store.icon(), 21., SOFT));
                d = d.child(
                    click(
                        format!("playing{player}"),
                        row,
                        self.friend_profile_action(player),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
                ry += 74.;
            }
            ry += 26.;
        }
        if !earlier.is_empty() {
            d = d.child(label(
                x,
                ry,
                rw,
                format!("Играли раньше  ·  {}", earlier.len()),
                21.,
                BOLD,
                WHITE,
            ));
            ry += 30.;
            let cols = if earlier.len() <= 4 {
                1
            } else {
                ((rw + 5.) / 50.).floor() as usize
            };
            let count = earlier.len();
            for (slot, (player, mins)) in earlier.into_iter().enumerate() {
                let person = &self.rt.contacts[player];
                let width = if cols == 1 { rw } else { 46. };
                let top = ry + (slot / cols) as f32 * if cols == 1 { 64. } else { 51. };
                let text = if mins > 0 {
                    format!("{}  ·  {}", person.store.label(), duration(mins))
                } else {
                    person.store.label().to_string()
                };
                let tile = if cols == 1 {
                    rect(x, top, width, 57.)
                        .rounded(px(12.))
                        .bg(rgba(0xffffff0b))
                        .child(rect(11., 9., 39., 39.).child(self.avatar(player, 39., true)))
                        .child(label(
                            63.,
                            18.,
                            rw - 103.,
                            person.name.clone(),
                            15.,
                            MED,
                            WHITE,
                        ))
                        .child(label(63., 39., rw - 103., text, 13., REG, MUTED))
                        .child(glyph(rw - 35., 28., "right", 16., SOFT))
                } else {
                    rect(x + (slot % cols) as f32 * 50., top, width, 46.)
                        .rounded_full()
                        .child(rect(3., 3., 40., 40.).child(self.avatar(player, 40., true)))
                };
                d = d.child(
                    click(
                        format!("past-{player}"),
                        tile,
                        self.friend_profile_action(player),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
            }
            ry += count.div_ceil(cols) as f32 * if cols == 1 { 64. } else { 51. } + 26.;
        }
        if multi_disk {
            let size = g
                .sources
                .first()
                .filter(|s| s.bytes > 0)
                .map(|s| super::space::amount(s.bytes))
                .or_else(|| (g.gb > 0).then(|| format!("{} ГБ", g.gb)));
            let caption = size.map_or_else(
                || format!("Диск {}", g.drive),
                |size| format!("Диск {}    ·    {size}", g.drive),
            );
            let folder = g
                .sources
                .first()
                .map(|s| s.dir.display().to_string())
                .unwrap_or_else(|| g.title.clone());
            let storage = rect(x, ry + 30., rw, 80.)
                .rounded(px(14.))
                .bg(rgba(0xffffff0e))
                .child(glyph(16., 40., "disk", 22., SOFT))
                .child(label(52., 27., rw - 113., caption, 15., MED, WHITE))
                .child(label(52., 53., rw - 113., folder, 13., REG, MUTED))
                .child(btn(
                    "disk-properties",
                    rw - 53.,
                    21.,
                    38.,
                    38.,
                    "",
                    "gear",
                    A::Show(D::Sources(i)),
                    cx,
                ));
            d = d
                .child(label(x, ry, rw, "Установка", 21., BOLD, WHITE))
                .child(storage);
            ry += 140.;
        }
        let (mut d, total) = self.picks(d, w, h, left_y.max(ry) + 28., cx);

        // One persistent control bar and one logo move between the banner and the viewport.
        let inset = mix(0., pad, dock);
        let bar_width = w + 2. * inset;
        let radius = 17. * (1. - dock);
        let mut panel = rect(-inset, bar_y, bar_width, bar_h)
            // A neutral zero-saturation hue is reserved by our D3D11 renderer
            // for live backdrop sampling, preserving GPUI's rounded mask.
            .bg(hsla(0.71875, 0., 0.105, 0.997))
            .rounded(px(radius))
            .block_mouse_except_scroll();
        let shift = mix(0., 177., dock);
        let wide = w >= 970.;
        let center = (bar_h - 2.) / 2.;
        let play_x = inset + 20. + shift;
        let metrics_start = play_x
            + if !g.owned {
                if wide {
                    176.
                } else {
                    150.
                }
            } else if wide {
                310.
            } else {
                274.
            };
        let caption = if self.rt.prefs.top_nav {
            0.
        } else {
            WINDOW_CONTROLS * dock
        };
        let end = w + inset - caption;
        panel =
            panel.child(self.actions(i, play_x, center - if wide { 24.5 } else { 21.5 }, wide, cx));
        let mut values = Vec::new();
        if let Some(stage) = self.rt.steam_launch_status(&g.uid) {
            values.push(("Запуск игры", stage.to_owned()));
        } else if let Some(t) = transfer {
            let span = (end - metrics_start - 20.).clamp(85., 345.);
            panel = panel.child(self.inline_progress(t, metrics_start, center - 23., span));
        } else if !g.owned {
            let prices = self.product_prices(i);
            let (best, usd) = self.rt.rates.compare(&prices, self.region);
            let span = ((end - metrics_start) / prices.len().max(1) as f32).min(186.);
            let converted = usd.len() == 2
                && usd.iter().all(Option::is_some)
                && prices.iter().any(|(_, v)| !v.contains('$'));
            let mut order = (0..prices.len()).collect::<Vec<_>>();
            order.sort_by_key(|i| Some(*i) != best);
            for (n, j) in order.into_iter().enumerate() {
                if span < 93. {
                    break;
                }
                let (name, value) = &prices[j];

                let steam = *name == "Steam";
                let store = if steam { Store::Steam } else { Store::Epic };
                if let Some(tile) = self.product_sale_tile(i, store, value, span - 18., cx) {
                    panel = panel.child(tile.left(px(metrics_start + span * n as f32 + 9.)).top(px(center - 24.)));
                    continue;
                }
                let mut text = value.clone();
                if converted
                    && span >= 158.
                    && !value.contains('$')
                    && usd[j].is_some_and(|v| v > 0.)
                {
                    text.push_str(&format!(" ≈ ${:.2}", usd[j].unwrap()));
                }
                let tile = rect(
                    metrics_start + span * n as f32,
                    center - 24.,
                    span - 8.,
                    48.,
                )
                .rounded(px(11.))
                .child(glyph(
                    11.,
                    14.,
                    if steam { "steam" } else { "epic" },
                    14.,
                    SOFT,
                ))
                .child(label(31., 14., span - 42., *name, 12., MED, SOFT))
                .child(label(11., 33., span - 22., text, 13., BOLD, WHITE));
                panel = panel.child(tile);
            }
        } else {
            if g.time > 0 {
                values.push(("Всего в игре", duration(g.time)));
            }
            if !g.last.is_empty() && g.last != "Нет запусков" {
                values.push((
                    if w < 890. {
                        "Последний раз"
                    } else {
                        "Последний запуск"
                    },
                    g.last_played_label(),
                ));
            }
            if g.recent > 0 {
                values.push(("За 14 дней", duration(g.recent)));
            }
        }
        // As the logo docks, fade the trailing metrics without snapping the
        // surviving columns to new positions when space runs out.
        let span = ((end - metrics_start) / values.len().max(1) as f32).max(126.);
        let indent = mix(12., 20., smooth((span - 126.) / 45.));
        for (n, (name, value)) in values.into_iter().enumerate() {
            let left = metrics_start + span * n as f32;
            let width = (end - left).min(span);
            let alpha = smooth((width - 84.) / 42.);
            if alpha == 0. {
                break;
            }
            let text_w = width - indent - 5.;
            panel = panel.child(
                rect(left, center - 24., width, 48.)
                    .opacity(alpha)
                    .child(rect(0., 5., 1., 38.).bg(rgba(0xffffff21)))
                    .child(label(indent, 12., text_w, name, 13.5, REG, MUTED))
                    .child(label(indent, 35., text_w, value, 15.5, MED, WHITE)),
            );
        }
        if dock > 0.76 {
            panel = panel.child(
                round(
                    "dockback",
                    inset - 4.,
                    center - 17.,
                    34.,
                    "back",
                    A::Back,
                    cx,
                )
                .opacity(smooth((dock - 0.76) / 0.24)),
            );
        }
        panel = panel.child(
            rect(0., 0., bar_width, bar_h)
                .rounded(px(radius))
                .border_color(rgba(0xffffff12))
                .border_b_1()
                .when(dock < 0.999, |el| el.border_t_1().border_l_1().border_r_1()),
        );
        d = d.child(panel).when(!opening, |el| {
            el.child(library_logo(g, logo_x, logo_y, logo_w, logo_h))
        });
        (d, total)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn vivid_covers_keep_the_sidebar_nearly_neutral() {
        for accent in [0xff0000, 0x0000ff, 0xffff00, 0x00ff00, 0xffffff, 0x000000] {
            assert_eq!(super::sidebar_color(accent, 0.), super::SIDE);
            let shade = super::sidebar_color(accent, 1.);
            let channels = [shade >> 16, (shade >> 8) & 255, shade & 255];
            assert!(channels.iter().all(|c| (23..=36).contains(c)));
        }
    }
}
