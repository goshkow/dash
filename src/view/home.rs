use super::*;

fn focus_rim(x: f32, w: f32, h: f32, seconds: f32) -> Div {
    let turn = (seconds / 9.).fract();
    let phase = turn * std::f32::consts::TAU;
    let (dy, dx) = phase.sin_cos();
    let light = linear_gradient(
        90. + turn * 360.,
        linear_color_stop(rgb(0x9ca5b3), 0.08),
        linear_color_stop(rgb(0xf6fcff), 0.85),
    );
    rect(x - 4., 6., w + 8., h + 8.)
        .rounded(px(16.))
        .bg(light)
        .shadow(vec![BoxShadow {
            offset: point(px(dx * 1.6), px(dy * 1.6)),
            blur_radius: px(5.),
            spread_radius: px(0.),
            color: rgba(0xb7dcff30).into(),
            inset: false,
        }])
        .child(rect(2., 2., w + 4., h + 4.).rounded(px(14.)).bg(rgb(BG)))
}

pub(crate) fn columns(w: f32) -> usize {
    if w > 1510. {
        6
    } else if w > 1050. {
        5
    } else if w > 800. {
        4
    } else {
        3
    }
}
pub(crate) fn grid(w: f32, _h: f32) -> (usize, f32, f32) {
    let n = columns(w);
    let gap = if w < 800. { 12. } else { 16. };
    (n, (w + gap) / n as f32 - gap, gap)
}
pub(crate) fn first_card(selected: usize, cols: usize, len: usize) -> usize {
    (selected / cols * cols).min(len.saturating_sub(cols))
}
pub(crate) fn tile_height(w: f32, h: f32) -> f32 {
    (grid(w, h).1 * 0.565).min(h * 0.235).round()
}
pub(crate) fn shelf_gap(_: f32) -> f32 {
    40.
}
pub(crate) fn hero_bounds(w: f32, h: f32, offset: f32) -> [f32; 4] {
    [
        0.,
        -offset,
        w,
        (h - 62. - tile_height(w, h) - shelf_gap(h)).max(304.),
    ]
}

pub(super) fn scene(g: &Game, w: f32, h: f32) -> Div {
    let iw = (h * 3.097).max(w);
    let dark = art::dark_logo(g.key);
    rect(0., 0., w, h)
        .overflow_hidden()
        .bg(rgb(BG))
        .when(g.key != "custom", |d| {
            d.child(
                picture(g.key, Hero, iw, h, 0.)
                    .absolute()
                    .left(px((w - iw) * 0.58))
                    .top_0(),
            )
        })
        .child(fade(
            w,
            h,
            90.,
            if dark { 0xfff3c33a } else { 0x100f10f9 },
            0x0e0d0e00,
            0.65,
        ))
        .child(fade(
            w,
            h,
            180.,
            if dark { 0x101010ec } else { 0x101010ad },
            0x10101000,
            if dark { 0.40 } else { 0.30 },
        ))
        .when(dark, |v| {
            v.child(fade(w, h, 0., 0x121212ee, 0x12121200, 0.50))
        })
        .child(fade(w, h, 0., 0x181818ff, 0x18181800, 0.48))
        .child(fade(w, h, 0., 0x181818ff, 0x18181800, 0.21))
}
impl Launcher {
    fn summary(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let owned = self.games.iter().filter(|g| self.public_game(g));
        let hours = owned.clone().map(|g| g.time).sum::<u32>() / 60;
        let large = w > 950.;
        let mid = (h / 2. + 7.).max(56.);
        let mut d = rect(0., 0., w, h).child(click(
            "weekly",
            rect(0., 0., w * 0.4, h)
                .child(label(
                    0.,
                    mid - 15.,
                    w * 0.4,
                    self.week_time(),
                    if large { 30. } else { 23. },
                    BOLD,
                    WHITE,
                ))
                .child(label(
                    0.,
                    mid + 14.,
                    w * 0.4,
                    "За последние две недели",
                    15.,
                    REG,
                    MUTED,
                )),
            A::Go(P::Stats),
            cx,
        ));
        let bw = (w * 0.195).min(220.);
        let start = w - 3. * bw;
        for (i, (_ic, value, cap, page)) in [
            (
                "game",
                owned.count().to_string(),
                "Игр в библиотеке",
                P::Games,
            ),
            (
                "clock",
                if hours >= 1000 {
                    format!("{} {:03}", hours / 1000, hours % 1000)
                } else {
                    hours.to_string()
                },
                "Часов в игре",
                P::Stats,
            ),
            (
                "disk",
                format!("{} ГБ", self.usage('*')),
                "На диске",
                P::Storage,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let x = start + i as f32 * bw;
            if i > 0 {
                d = d.child(rect(x, mid - 20., 1., 45.).bg(rgb(EDGE)));
            }
            let stat = rect(x + 4., mid - 32., bw - 8., 70.)
                .rounded(px(11.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(2.))
                .child(row().gap(px(10.)).child(font(
                    value,
                    if large { 26. } else { 21. },
                    BOLD,
                    WHITE,
                )))
                .child(font(cap, if large { 14. } else { 12. }, REG, MUTED));
            d = d.child(
                click(format!("stat{i}"), stat, A::Go(page), cx).hover(|s| s.bg(rgb(PANEL))),
            );
        }
        d
    }
    pub(super) fn actions(&self, i: usize, x: f32, y: f32, wide: bool, cx: &mut Cx) -> Div {
        let g = &self.games[i];
        let playing = self.is_playing(g);
        let details = self.page == P::Game(i);
        let starting = self.rt.starting.contains(&g.uid);
        let h = if wide { 49. } else { 43. };
        let w = if wide { 150. } else { 132. };
        let transfer = self.transfer_for(g);
        let (symbol, caption) = if starting {
            ("x", "Отменить")
        } else if playing && details {
            ("game", "В игре")
        } else if playing {
            ("info", "Об игре")
        } else if let Some(index) = transfer {
            let t = &self.rt.transfers[index];
            let (title, icon) = if self.transfer_pending(t) {
                ("Загрузки", "download")
            } else {
                t.command()
            };
            (icon, title)
        } else if !g.owned {
            (
                "bag",
                if self.waiting_for_store(i) {
                    "Проверка…"
                } else if self.product_prices(i).iter().any(|p| p.1 == "Бесплатно") {
                    "Получить"
                } else {
                    "Купить"
                },
            )
        } else if g.installed() {
            ("play", "Играть")
        } else {
            ("download", "Установить")
        };
        let play = rect(0., 0., w, h)
            .rounded_full()
            .bg(rgb(0xfafafa))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(icon(symbol, 19., BG))
            .child(font(caption, if wide { 17. } else { 15. }, BOLD, BG));
        if !g.owned {
            if self.waiting_for_store(i) {
                return rect(x, y, w, h).child(play.opacity(0.7));
            }
            return rect(x, y, w, h).child(
                click("buy-product", play, self.product(i), cx).hover(|s| s.bg(rgb(0xdedede))),
            );
        }
        rect(x, y, w + h * 2. + 28., h)
            .child(if starting {
                click(
                    "cancel-launch",
                    play,
                    A::Ui(Cmd::Game(i, GameAction::Cancel)),
                    cx,
                )
                .hover(|s| s.bg(rgb(0xdddddd)))
                .into_any_element()
            } else if playing && details {
                play.bg(rgb(GREEN)).into_any_element()
            } else {
                let action = if let Some(index) = transfer.filter(|_| !playing) {
                    A::Ui(Cmd::Transfer(index))
                } else if playing {
                    A::Ui(Cmd::Open(i, self.studio.hero))
                } else {
                    A::Run(i)
                };
                click("play", play, action, cx)
                    .hover(|el| el.bg(rgb(0xdedede)))
                    .into_any_element()
            })
            .child(round(
                "fav",
                w + 12.,
                0.,
                h,
                if g.favorite { "heart_on" } else { "heart" },
                A::Favorite(i),
                cx,
            ))
            .child(round(
                "manage",
                w + h + 23.,
                0.,
                h,
                "more",
                A::Show(D::Manage(i)),
                cx,
            ))
    }
    pub(crate) fn hero_status(&self, game: &Game) -> &'static str {
        if self.is_playing(game) {
            "ВЫ СЕЙЧАС В ИГРЕ"
        } else if self.rt.starting.contains(&game.uid) {
            "ИГРА ЗАПУСКАЕТСЯ"
        } else if let Some(index) = self.transfer_for(game) {
            if self.rt.transfers[index].phase == library::downloads::Phase::Update {
                "ДОСТУПНО ОБНОВЛЕНИЕ"
            } else {
                "В ЗАГРУЗКАХ"
            }
        } else if game.installed() {
            "ПРОДОЛЖИТЬ ИГРУ"
        } else {
            "В БИБЛИОТЕКЕ"
        }
    }

    fn hero(&self, id: usize, w: f32, hh: f32, stats: f32, cx: &mut Cx) -> Div {
        let g = &self.games[id];
        let pad = self.studio.pad;
        let full = w + 2. * pad;
        let x = pad + 9.;
        let action = A::Ui(Cmd::Open(id, self.studio.hero));
        let wide = w >= 840.;
        let ay = hh * 0.742;
        let lift = if self.motion {
            self.scroll.min(hh) * 0.14
        } else {
            0.
        };
        let ay = ay + lift;
        let mut back = rect(-pad, lift, full, hh);
        if !self.sharing_banner() {
            let top = self.studio.inset[1];
            back = back.child(scene(g, full, hh + top).top(px(-top)));
            if let Some((game, t)) = self.studio.banner.and_then(|(old, t)| {
                self.games
                    .get(old)
                    .filter(|g| self.visible(g))
                    .map(|game| (game, t))
            }) {
                back = back.child(
                    scene(game, full, hh + top)
                        .top(px(-top))
                        .opacity(1. - motion::smooth(t)),
                );
            }
        }
        let info = rect(x, hh * 0.627, w - 20., 25.)
            .flex()
            .items_center()
            .gap(px(10.))
            .child(icon(g.store.icon(), 18., WHITE))
            .child(font(g.store.label(), 15., MED, WHITE))
            .child(font("·", 16., MED, SOFT))
            .child(font(duration(g.time), 15., MED, WHITE))
            .when(!self.is_playing(g), |d| {
                d.child(font("·", 16., MED, SOFT))
                    .child(font(g.last.clone(), 15., REG, SOFT))
            });
        back = back
            .child(label(
                x,
                (hh * 0.29).max(85.),
                w - 30.,
                self.hero_status(g),
                13.,
                BOLD,
                if self.is_playing(g) {
                    GREEN
                } else if art::dark_logo(g.key) {
                    0x1b1b1b
                } else {
                    0xd7d5d7
                },
            ))
            .child(self.rotating_logo(g, x, hh * 0.353, w * 0.37, hh * 0.215))
            .child(info);
        let clock = rect(9., lift + (hh * 0.085).clamp(23., 35.), 344., 31.)
            .flex()
            .items_center()
            .gap(px(9.))
            .child(font(self.week_time(), 17., BOLD, WHITE))
            .child(font("за последние 14 дней", 14.5, REG, 0xd4d3d4))
            .child(icon("right", 15., MUTED));
        let mut d = rect(0., 0., w, hh)
            .child(context::contextual(
                click("feature", back, action, cx),
                id,
                cx,
            ))
            .child(
                click("week-link", clock, A::ScrollTo(stats - 32.), cx).hover(|s| s.opacity(0.78)),
            )
            .child(self.actions(id, 9., ay, wide, cx));
        let people = self.players(g).collect::<Vec<_>>();
        if let Some(t) = self.active_transfer(g) {
            let left = if wide { 320. } else { 283. };
            d = d.child(self.inline_progress(t, left, ay, (w - left).clamp(110., 300.)));
        } else if !people.is_empty() {
            let names = match people.as_slice() {
                [a] => format!("{} в игре", self.rt.contacts[*a].name),
                [a, b] => format!(
                    "{} и {} в игре",
                    self.rt.contacts[*a].name, self.rt.contacts[*b].name
                ),
                _ => format!("Друзья в игре  ·  {}", people.len()),
            };
            let names = if names.chars().count() > 26 || !wide {
                format!("Друзья в игре  ·  {}", people.len())
            } else {
                names
            };
            let span = (w - 290.).min(365.);
            let group = rect(w - span, ay + if wide { 3. } else { 0. }, span, 43.)
                .flex()
                .items_center()
                .justify_end()
                .gap(px(10.))
                .child(self.stack(&people, if wide { 36. } else { 28. }))
                .child(font(names, 14., MED, WHITE))
                .child(icon("right", 16., SOFT));
            d = d.child(click("playing", group, action, cx).hover(|s| s.opacity(0.76)));
        }
        d
    }
    fn home_strip(
        &self,
        mut d: Div,
        ids: &[usize],
        w: f32,
        h: f32,
        top: f32,
        picks: f32,
        cx: &mut Cx,
    ) -> Div {
        let tab = self.studio.home_tab;
        let (cols, cw, gap) = grid(w, h);
        let ch = tile_height(w, h);
        let compact = w < 795.;
        let tiny = w < 655.;
        let mut left = 0.;
        let selected = self.slide % ids.len().max(1);
        for (i, (kind, title)) in [
            (HomeTab::Recent, "Недавние"),
            (HomeTab::Loved, "Любимое"),
            (HomeTab::Friends, "С друзьями"),
        ]
        .into_iter()
        .enumerate()
        {
            let tw = if compact {
                [102., 99., 110.][i]
            } else {
                [128., 119., 145.][i]
            };
            let active = tab == kind;
            let name = rect(left, top - 65., tw - 5., 42.).child(label(
                0.,
                21.,
                tw - 5.,
                title,
                if compact { 16. } else { 20. },
                if active { BOLD } else { MED },
                if active { WHITE } else { 0x9d9d9d },
            ));
            d = d.child(
                click(format!("home-tab-{i}"), name, A::HomeTab(kind), cx)
                    .hover(|s| s.opacity(0.76)),
            );
            left += tw;
        }
        let shuffle = if tiny { 40. } else { 178. };
        let chooser = rect(w - shuffle, top - 64., shuffle, 39.)
            .rounded_full()
            .bg(rgba(0xffffff11))
            .border_1()
            .border_color(rgba(0xffffff14))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(9.))
            .child(icon("shuffle", 16., WHITE))
            .when(!tiny, |s| s.child(font("Подобрать игру", 14.5, MED, WHITE)));
        d = d.child(
            click("choose-game", chooser, A::ScrollTo(picks - 38.), cx).hover(|s| s.bg(rgb(HOVER))),
        );
        if ids.is_empty() {
            let message = if tab == HomeTab::Friends {
                "Сейчас друзья не играют в игры из вашей библиотеки"
            } else {
                "Добавьте игры в избранное или запустите игру из библиотеки"
            };
            return d.child(label(0., top + 35., w, message, 16., REG, SOFT));
        }
        let first = first_card(selected, cols, ids.len());
        if ids.len() > cols {
            let last = ids.len() - cols;
            let prev = if first % cols == 0 {
                first.saturating_sub(cols)
            } else {
                first - first % cols
            };
            for (right, name, idx) in [
                (false, "left", prev),
                (true, "right", (first + cols).min(ids.len() - 1)),
            ] {
                let x = w - shuffle - if right { 54. } else { 99. };
                if (right && first < last) || (!right && first > 0) {
                    d = d.child(round(
                        format!("home-{name}"),
                        x,
                        top - 64.,
                        39.,
                        name,
                        A::Slide(idx),
                        cx,
                    ));
                } else {
                    d = d.child(
                        rect(x, top - 64., 39., 39.)
                            .rounded_full()
                            .bg(rgba(0xffffff08))
                            .child(glyph(11., 19.5, name, 17., 0x646464)),
                    );
                }
            }
        }
        let cursor = (first as f32 + self.studio.home_motion.offset)
            .clamp(0., ids.len().saturating_sub(cols) as f32);
        let t = motion::smooth(self.studio.tab_enter);
        let mut strip = rect(-10., top - 10. + (1. - t) * 7., w + 20., ch + 62.)
            .overflow_hidden()
            .opacity(t);
        let seconds = if self.motion {
            self.start.elapsed().as_secs_f32()
        } else {
            0.
        };
        strip = strip.child(focus_rim(
            (selected as f32 + self.studio.rim - cursor) * (cw + gap) + 10.,
            cw,
            ch,
            seconds,
        ));
        for (n, &i) in ids
            .iter()
            .enumerate()
            .take(cursor.ceil() as usize + cols)
            .skip(cursor.floor() as usize)
        {
            let g = &self.games[i];
            let hot = n == selected;
            let x = (n as f32 - cursor) * (cw + gap) + 10.;
            let key = 1000 + i as u64;
            let mut tile = rect(0., 0., cw, ch)
                .rounded(px(12.))
                .bg(rgb(PANEL))
                .overflow_hidden()
                .child(self.spotlight_thumbnail(key, g, cw, ch, 12.))
                .child(cover_outline(cw, ch, 12.));
            if !g.available(None, true) {
                tile = tile.child(
                    rect(cw - 33., ch - 33., 26., 26.)
                        .rounded_full()
                        .bg(rgba(0x121212bf))
                        .child(glyph(6., 13., "download", 14., WHITE)),
                );
            }
            let caption = if self.is_playing(g) {
                "Сейчас в игре".into()
            } else {
                match tab {
                    HomeTab::Recent => g.last.clone(),
                    HomeTab::Loved => {
                        if g.favorite {
                            "В избранном".to_string()
                        } else {
                            format!("{} всего", duration(g.time))
                        }
                    }
                    HomeTab::Friends => format!("В игре  ·  {}", self.players(g).count()),
                }
            };
            let card = rect(x, 10., cw, ch + 42.)
                .child(tile)
                .child(glyph(2., ch + 24., g.store.icon(), 15., 0xb6b6b6))
                .child(label(23., ch + 24., cw - 24., caption, 13.5, REG, SOFT));
            let action = if hot {
                A::Ui(Cmd::Open(i, self.studio.hero))
            } else {
                A::Slide(n)
            };
            let button = click(format!("home-card-{n}"), card, action, cx).on_hover(
                cx.listener(move |app, inside: &bool, _, cx| app.hover_title(key, *inside, cx)),
            );
            strip = strip.child(context::contextual(button, i, cx));
        }
        d.child(strip)
    }
    fn friend_shelf(&self, now: u64) -> Vec<(usize, Vec<usize>, usize, u64)> {
        let mut by_key = std::collections::HashMap::new();
        for (i, g) in self.games.iter().enumerate() {
            if self.hidden(g) || self.rt.prefs.private.contains(&g.uid) {
                continue;
            }
            if g.steam > 0 {
                by_key.insert(format!("steam:{}", g.steam), i);
            }
            by_key.insert(model::normalize(&g.title), i);
        }
        let mut groups = std::collections::BTreeMap::<usize, (Vec<usize>, usize, u64)>::new();
        for (n, f) in self.rt.contacts.iter().enumerate() {
            if f.availability == Availability::Private {
                continue;
            }
            let current = self
                .contact_game(n)
                .filter(|i| !self.rt.prefs.private.contains(&self.games[*i].uid));
            if let Some(i) = current {
                let (ids, live, _) = groups.entry(i).or_default();
                ids.insert(0, n);
                *live += 1;
            }
            for (key, _) in &f.played {
                let Some(&i) = by_key.get(key) else { continue };
                if current == Some(i) {
                    continue;
                }
                let at = f.last_played.get(key).copied().unwrap_or_default();
                if at != 0 && now.saturating_sub(at) > 30 * 86400 {
                    continue;
                }
                let (ids, _, last) = groups.entry(i).or_default();
                if !ids.contains(&n) {
                    ids.push(n);
                }
                *last = (*last).max(at);
            }
        }
        let mut result = groups
            .into_iter()
            .map(|(i, (ids, n, t))| (i, ids, n, t))
            .collect::<Vec<_>>();
        result.sort_by_key(|(_, ids, n, t)| std::cmp::Reverse((*n, *t > 0, ids.len(), *t)));
        result
    }
    pub(super) fn home(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let [_, _, _, hh] = hero_bounds(w, h, 0.);
        let top = hh + shelf_gap(h);
        let stats = top + tile_height(w, h) + 94.;
        let (mut d, stats) = self.giveaways(rect(0., 0., w, h), w, stats, cx);
        let picks = stats + 176.;
        if !self.games.iter().any(|g| self.public_game(g)) {
            return (d.child(panel(0.,0.,w,hh,18.).child(label(40.,hh*0.32,w-80.,"В библиотеке пока нет игр",29.,BOLD,WHITE))
            .child(label(40.,hh*0.48,w-80.,"Добавьте игру из файла или обновите библиотеку после установки Steam или Epic Games.",16.,REG,SOFT))
            .child(btn("empty-library",40.,hh*0.65,205.,46.,"В библиотеку","library",A::Go(P::Games),cx))),h);
        }
        let computed;
        let ids = if let Some(row) = &self.rt.home_frame {
            row
        } else {
            computed = self.home_ids(self.studio.home_tab, library::now());
            &computed
        };
        let current = ids
            .get(self.slide % ids.len().max(1))
            .copied()
            .unwrap_or_else(|| self.current());
        if self.scroll < hh {
            d = d.child(self.hero(current, w, hh, stats, cx));
        }
        d = self.home_strip(d, ids, w, h, top, picks, cx);
        if stats < self.scroll + h + 30. {
            d = d
                .child(label(0., stats, w - 196., "Статистика", 23., BOLD, WHITE))
                .child(
                    click(
                        "stats-full",
                        rect(w - 177., stats - 19., 177., 38.)
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .child(font("Подробнее", 15., MED, SOFT))
                            .child(icon("arrow", 17., SOFT)),
                        A::Go(P::Stats),
                        cx,
                    )
                    .hover(|s| s.opacity(0.75)),
                )
                .child(
                    panel(0., stats + 33., w, 99., 16.)
                        .child(self.summary(w - 48., 99., cx).left(px(24.)).top(px(-6.))),
                );
        }
        let (mut d, mut y) = self.picks(d, w, h, picks, cx);
        let now = library::now();
        let friends = self.friend_shelf(now);
        let cols = if w > 1150. {
            4
        } else if w > 820. {
            3
        } else {
            2
        };
        let cw = (w + 16.) / cols as f32 - 16.;
        let ph = cw * 0.52;
        if !friends.is_empty() {
            y += 24.;
            d = d.child(label(
                0.,
                y,
                w,
                "Во что играют ваши друзья",
                23.,
                BOLD,
                WHITE,
            ));
            y += 36.;
            if y < self.scroll + h + 50. && y + ph + 60. > self.scroll {
                for (n, (i, people, count, last)) in friends.into_iter().take(cols).enumerate() {
                    let avatars = 30. + (people.len().min(3) - 1) as f32 * 21.6;
                    let text = if count > 0 {
                        format!("Сейчас играют · {count}")
                    } else if last > 0 {
                        format!("Недавно играли · {}", people.len())
                    } else {
                        format!("Играли · {}", people.len())
                    };
                    let x = n as f32 * (cw + 16.);
                    let g = &self.games[i];
                    let card = rect(x, y, cw, ph + 61.)
                        .child(self.spotlight_thumbnail(50000 + i as u64, g, cw, ph, 13.))
                        .child(label(0., ph + 20., cw, g.title.clone(), 16., MED, WHITE))
                        .child(rect(0., ph + 33., avatars, 30.).child(self.stack(&people, 30.)))
                        .child(label(
                            avatars + 8.,
                            ph + 48.,
                            cw - avatars - 8.,
                            text,
                            13.,
                            REG,
                            if count > 0 { GREEN } else { SOFT },
                        ));
                    d = d.child(
                        click(
                            format!("active-game-{i}"),
                            card,
                            A::Ui(Cmd::Open(i, [x, y - self.scroll, cw, ph])),
                            cx,
                        )
                        .hover(|s| s.opacity(0.82)),
                    );
                }
            }
            y += ph + 88.;
        }
        if let Some(page) = &self.rt.shop {
            let rows = page
                .chart
                .iter()
                .filter(|r| {
                    r.released <= now
                        && now - r.released < 30 * 86400
                        && !self.blocked(r.offer.id, &r.offer.name)
                })
                .take(cols)
                .collect::<Vec<_>>();
            if !rows.is_empty() {
                y += 24.;
                d = d.child(label(0., y, w, "Новые игры за 30 дней", 23., BOLD, WHITE));
                y += 36.;
                if y < self.scroll + h + 50. {
                    for (n, row) in rows.iter().enumerate() {
                        let o = &row.offer;
                        let tile = rect(n as f32 * (cw + 16.), y, cw, ph + 65.)
                            .child(Self::offer_banner(o, cw, ph))
                            .child(label(0., ph + 20., cw, o.name.clone(), 16., MED, WHITE))
                            .child(label(
                                0.,
                                ph + 44.,
                                cw,
                                format!("{} · {}", row.date, o.cost),
                                14.,
                                REG,
                                SOFT,
                            ));
                        d = d.child(
                            click(
                                format!("home-release-{n}"),
                                tile,
                                A::Ui(Cmd::Product(studio::Product::Steam(o.id))),
                                cx,
                            )
                            .hover(|s| s.opacity(0.84)),
                        );
                    }
                }
                y += ph + 82.;
            }
        }
        (d, y)
    }
}
