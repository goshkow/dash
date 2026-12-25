use super::*;
use library::downloads::{Phase, Transfer};

fn bytes(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2} ГБ", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.1} МБ", n as f64 / 1e6)
    } else {
        format!("{} КБ", n / 1000)
    }
}
impl Launcher {
    pub(super) fn transfer_pending(&self, t: &Transfer) -> bool {
        self.rt
            .steam_request
            .is_some_and(|(id, _)| t.target == Target::Steam(id))
            && matches!(t.phase, Phase::Update | Phase::Queued | Phase::Paused)
    }
    pub(super) fn active_transfer(&self, g: &Game) -> Option<&Transfer> {
        self.transfer_for(g)
            .and_then(|i| self.rt.transfers.get(i))
            .filter(|t| t.phase != Phase::Update || self.transfer_pending(t))
    }
    fn meter(&self, w: f32, value: Option<f32>) -> Div {
        let p = value.unwrap_or(0.24);
        let x = if value.is_none() {
            (w - w * p) * (0.5 - 0.5 * (self.start.elapsed().as_secs_f32() * 3.5).cos())
        } else {
            0.
        };
        rect(0., 0., w, 5.)
            .bg(rgb(0x41454b))
            .rounded_full()
            .child(rect(x, 0., w * p, 5.).rounded_full().bg(rgb(0x4caafa)))
    }
    pub(super) fn inline_progress(&self, t: &Transfer, x: f32, y: f32, w: f32) -> Div {
        let pending = self.transfer_pending(t);
        let status = if pending {
            "Запрос отправлен"
        } else {
            t.phase.label()
        };
        let value = if pending { None } else { t.progress() };
        let count = if let Some(v) = value {
            format!(
                "{:.1}%  ·  {} / {}",
                v * 100.,
                bytes(t.done),
                bytes(t.total)
            )
        } else if t.total > 0 {
            format!("Объём · {}", bytes(t.total))
        } else {
            "Ждём данные клиента".into()
        };
        rect(x, y, w, 46.)
            .child(label(0., 6., w, status, 13., BOLD, 0x78bfff))
            .child(label(0., 25., w, count, 13., MED, WHITE))
            .child(self.meter(w, value).top(px(41.)))
    }
    pub(super) fn download_game(&self, t: &Transfer) -> Option<usize> {
        self.games.iter().position(|g| {
            g.sources.iter().any(|s| t.matches(&s.target)) || t.target == Target::Steam(g.steam)
        })
    }
    pub(super) fn show_download(&self, t: &Transfer) -> bool {
        !self.blocked(
            if let Target::Steam(id) = t.target {
                id
            } else {
                0
            },
            &t.title,
        ) && self
            .download_game(t)
            .is_none_or(|i| !self.hidden(&self.games[i]))
    }
    pub(super) fn download_count(&self) -> usize {
        self.rt
            .transfers
            .iter()
            .filter(|t| self.show_download(t))
            .count()
    }
    pub(super) fn app_update_panel(&self, y: f32, w: f32, cx: &mut Cx) -> Div {
        let update = &self.rt.updater;
        let mut d = panel(0., y, w, 64., 13.)
            .child(glyph(18., 32., "download", 20., 0x74bcff))
            .child(label(
                52.,
                32.,
                w - if update.action().is_some() { 235. } else { 72. },
                update.label(),
                15.,
                MED,
                WHITE,
            ));
        if let Some(action) = update.action() {
            d = d.child(chip(
                "app-update",
                w - 172.,
                13.,
                158.,
                action,
                true,
                A::AppUpdate,
                cx,
            ));
        }
        if let crate::update::State::Downloading(_, percent) = update.state {
            d = d.child(
                rect(52., 50., w - 76., 3.)
                    .rounded_full()
                    .bg(rgb(HOVER))
                    .child(
                        rect(0., 0., (w - 76.) * percent as f32 / 100., 3.)
                            .rounded_full()
                            .bg(rgb(0x74bcff)),
                    ),
            );
        }
        d
    }
    pub(super) fn downloads(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let mut d = rect(0., 0., w, h)
            .child(btn(
                "download-back",
                0.,
                43.,
                42.,
                39.,
                "",
                "left",
                A::Back,
                cx,
            ))
            .child(label(58., 62., w - 58., "Загрузки", 31., BOLD, WHITE));
        let cw = (w - 16.) * 0.5;
        for (n, store) in [Store::Steam, Store::Epic].into_iter().enumerate() {
            let count = self
                .rt
                .transfers
                .iter()
                .filter(|t| t.target.store() == store && self.show_download(t))
                .count();
            let x = n as f32 * (cw + 16.);
            d = d.child(
                panel(x, 115., cw, 115., 15.)
                    .child(glyph(20., 32., store.icon(), 23., WHITE))
                    .child(label(
                        55.,
                        32.,
                        cw - 76.,
                        format!("{}    ·    {count}", store.label()),
                        19.,
                        BOLD,
                        WHITE,
                    ))
                    .child(btn(
                        format!("queue-{n}"),
                        17.,
                        60.,
                        cw - 85.,
                        37.,
                        if n == 0 {
                            "Открыть загрузки Steam"
                        } else {
                            "Библиотека Epic Games"
                        },
                        "external",
                        A::Ui(Cmd::DownloadClient(store, false)),
                        cx,
                    ))
                    .child(btn(
                        format!("options-{n}"),
                        cw - 59.,
                        60.,
                        41.,
                        37.,
                        "",
                        "gear",
                        A::Ui(Cmd::DownloadClient(store, true)),
                        cx,
                    )),
            );
        }
        let info = if self.rt.transfer_msg.is_empty() {
            "Скорость и прогресс рассчитываются по данным клиентов. Лимиты скорости настраиваются в каждом клиенте."
        } else {
            &self.rt.transfer_msg
        };
        d = d.child(label(0., 261., w, info.to_string(), 14., REG, SOFT));
        let mut y = 306.;
        if self.rt.updater.state != crate::update::State::Off {
            d = d.child(self.app_update_panel(y, w, cx));
            y += 88.;
        }
        for updates in [false, true] {
            let mut heading = false;
            for (n, t) in self.rt.transfers.iter().enumerate() {
                if !self.show_download(t) || (t.phase == Phase::Update) != updates {
                    continue;
                }
                if !heading {
                    heading = true;
                    d = d.child(label(
                        0.,
                        y,
                        w,
                        if updates {
                            "Доступные обновления"
                        } else {
                            "Очередь"
                        },
                        22.,
                        BOLD,
                        WHITE,
                    ));
                    y += 34.;
                }
                let i = self.download_game(t);
                let pic = if w < 870. { 107. } else { 192. };
                let title = i.map_or_else(|| t.title.clone(), |i| self.games[i].title.clone());
                let mut row = panel(0., y, w, 126., 15.);
                if let Some(i) = i {
                    row = row.child(click(
                        format!("task-{i}-{n}"),
                        rect(10., 10., pic, 106.)
                            .rounded(px(11.))
                            .bg(rgb(HOVER))
                            .child(picture(self.games[i].key, Small, pic, 106., 11.)),
                        A::Go(P::Game(i)),
                        cx,
                    ));
                } else {
                    row = row.child(glyph(
                        10. + pic * 0.5,
                        62.,
                        t.target.store().icon(),
                        34.,
                        SOFT,
                    ));
                }
                let x = pic + 31.;
                let inner = w - x - if updates { 205. } else { 180. };
                row = row
                    .child(label(x, 30., inner, title, 18., BOLD, WHITE))
                    .child(glyph(x, 61., t.target.store().icon(), 16., MUTED));
                let mut note = t.phase.label().to_string();
                if let Some(disk) = t.disk {
                    note.push_str(&format!("  ·  Диск {disk}"));
                }
                if let Some(value) = t.progress() {
                    if updates && t.done == 0 {
                        note.push_str(&format!("    ·    {}", bytes(t.total)));
                    } else {
                        note.push_str(&format!(
                            "    ·    {:.1}%    ·    {} / {}",
                            value * 100.,
                            bytes(t.done),
                            bytes(t.total)
                        ));
                    }
                    if t.speed > 0 {
                        let eta = t
                            .eta()
                            .map(|seconds| {
                                if seconds >= 3600 {
                                    format!(
                                        "  ·  ≈ {} ч {} мин",
                                        seconds / 3600,
                                        seconds % 3600 / 60
                                    )
                                } else if seconds > 59 {
                                    format!("  ·  ≈ {} мин", seconds / 60)
                                } else {
                                    format!("  ·  ≈ {seconds} с")
                                }
                            })
                            .unwrap_or_default();
                        row = row.child(label(
                            x,
                            108.,
                            inner,
                            format!("{}/с{eta}", bytes(t.speed)),
                            13.,
                            MED,
                            MUTED,
                        ));
                    }
                    row = row.child(
                        rect(x, 84., inner, 6.)
                            .rounded_full()
                            .bg(rgb(0x424242))
                            .when(value > 0., |bar| {
                                bar.child(
                                    rect(0., 0., inner * value, 6.)
                                        .rounded_full()
                                        .bg(rgb(GREEN)),
                                )
                            }),
                    );
                }
                if t.progress().is_none()
                    && matches!(
                        t.phase,
                        Phase::Downloading | Phase::Staging | Phase::Waiting | Phase::Verifying
                    )
                {
                    if t.total > 0 {
                        note.push_str(&format!("  ·  {}", bytes(t.total)));
                    }
                    row = row.child(self.meter(inner, None).left(px(x)).top(px(84.)));
                }
                if let Some((done, total)) = t.staged.filter(|(done, total)| {
                    *done > 0 && *total > 0 && t.phase == Phase::Downloading
                }) {
                    let value = (done as f32 / total as f32).clamp(0., 1.);
                    let x2 = x + inner * 0.47;
                    row = row.child(
                        label(
                            x2,
                            108.,
                            inner * 0.53,
                            format!("Файлы · {:.1}%", value * 100.),
                            12.,
                            MED,
                            SOFT,
                        )
                        .text_align(TextAlign::Right),
                    );
                }
                row = row.child(label(x + 23., 61., inner - 23., note, 14., MED, SOFT));
                if self.transfer_pending(t) {
                    d = d.child(row.child(label(
                        w - 178.,
                        61.,
                        158.,
                        "Запрос отправлен",
                        14.,
                        MED,
                        0x78bfff,
                    )));
                    y += 142.;
                    continue;
                }
                if matches!(t.phase, Phase::Waiting | Phase::Staging | Phase::Verifying)
                    || matches!(t.target, Target::Steam(_)) && t.phase == Phase::Downloading
                {
                    d = d.child(row);
                    y += 142.;
                    continue;
                }
                let (name, symbol) = t.command();
                let command = Cmd::Transfer(n);
                let update = if let Target::Steam(id) = t.target {
                    (updates && id > 0).then_some(id)
                } else {
                    None
                };
                if let Some(id) = update {
                    row = row.child(btn(
                        format!("patch-play-{id}"),
                        w - 188.,
                        68.,
                        168.,
                        38.,
                        "Обновить и играть",
                        "play",
                        A::Ui(Cmd::UpdateAndPlay(id)),
                        cx,
                    ));
                }
                if t.cancellable() {
                    row = row.child(btn(
                        format!("cancel-task-{n}"),
                        w - 158.,
                        68.,
                        138.,
                        38.,
                        "Отменить",
                        "x",
                        A::Ui(Cmd::AskCancel(n)),
                        cx,
                    ));
                }
                d = d.child(row.child(btn(
                    format!("transfer{n}"),
                    if update.is_some() { w - 188. } else { w - 158. },
                    if t.cancellable() || update.is_some() {
                        20.
                    } else {
                        41.
                    },
                    if update.is_some() { 168. } else { 138. },
                    if t.cancellable() || update.is_some() {
                        38.
                    } else {
                        44.
                    },
                    name,
                    symbol,
                    A::Ui(command),
                    cx,
                )));
                y += 142.;
            }
            if heading {
                y += 24.;
            }
        }
        if self.download_count() == 0 {
            d = d
                .child(
                    label(
                        0.,
                        y + 40.,
                        w,
                        "В очереди пока нет загрузок",
                        21.,
                        MED,
                        SOFT,
                    )
                    .text_align(TextAlign::Center),
                )
                .child(btn(
                    "to-games",
                    w * 0.5 - 105.,
                    y + 82.,
                    210.,
                    43.,
                    "Выбрать игру",
                    "library",
                    A::Go(P::Games),
                    cx,
                ));
            y += 172.;
        }
        (d, y + 42.)
    }
    pub(super) fn showcase(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let games: Vec<_> = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| self.public_game(g))
            .collect();
        let mut d = rect(0., 0., w, h)
            .child(btn(
                "profile-back",
                0.,
                43.,
                42.,
                39.,
                "",
                "left",
                A::Back,
                cx,
            ))
            .child(label(58., 61., w - 263., "Профиль DASH", 30., BOLD, WHITE))
            .child(btn(
                "accounts",
                w - 186.,
                43.,
                186.,
                40.,
                "Подключения",
                "gear",
                A::Show(D::Profile),
                cx,
            ));
        let top = games.iter().max_by_key(|(_, g)| g.time).map(|p| p.1);
        let mut card = rect(0., 113., w, 202.)
            .bg(rgb(PANEL))
            .rounded(px(18.))
            .overflow_hidden();
        if let Some(g) = top.filter(|g| g.key != "custom") {
            card = card
                .child(picture(g.key, Small, w, 202., 18.).opacity(0.44))
                .child(fade(w, 202., 90., 0x141414fa, 0x15151522, 0.9).rounded(px(18.)));
        }
        let mut avatar = rect(25., 26., 62., 62.)
            .rounded_full()
            .bg(rgb(HOVER))
            .flex()
            .items_center()
            .justify_center();
        avatar = if let Some(file) = &self.rt.avatar {
            avatar.child(art::framed(img(file.clone()), 62., 62., 31.))
        } else {
            avatar.child(img("dash.svg").size(px(32.)))
        };
        card = card
            .child(avatar)
            .child(label(106., 56., w - 180., self.name(), 27., BOLD, WHITE));
        let unlocked = games
            .iter()
            .filter_map(|(_, g)| g.trophies)
            .map(|t| t.0)
            .sum::<u32>();
        let complete = games
            .iter()
            .filter(|(_, g)| g.trophies.is_some_and(|(n, m)| n == m && m > 0))
            .count();
        let columns = [
            ("Игры", games.len().to_string()),
            (
                "Время в играх",
                duration(games.iter().map(|(_, g)| g.time).sum()),
            ),
            ("Достижения", unlocked.to_string()),
            ("На 100%", complete.to_string()),
        ];
        let col = (w - 50.) / 4.;
        for (n, (title, value)) in columns.into_iter().enumerate() {
            let x = 25. + col * n as f32;
            card = card
                .child(label(x, 122., col, title, 14., MED, SOFT))
                .child(label(
                    x,
                    159.,
                    col,
                    value,
                    if col < 190. { 18. } else { 23. },
                    BOLD,
                    WHITE,
                ));
        }
        d = d.child(rounded_edges(card, w, 202., 18.));
        let cw = (w - 16.) / 2.;
        for (n, store) in [Store::Steam, Store::Epic].into_iter().enumerate() {
            let count = games
                .iter()
                .filter(|(_, g)| g.available(Some(store), false))
                .count();
            let target = match store {
                Store::Steam if self.rt.user != 0 => A::Ui(Cmd::OwnProfile),
                Store::Epic if count > 0 => A::Ui(Cmd::External(Route::Games)),
                _ => A::Show(D::Profile),
            };
            let row = rect((cw + 16.) * n as f32, 333., cw, 77.)
                .rounded(px(12.))
                .bg(rgb(PANEL))
                .child(glyph(20., 38., store.icon(), 25., WHITE))
                .child(label(61., 26., cw - 110., store.label(), 17., BOLD, WHITE))
                .child(label(
                    61.,
                    52.,
                    cw - 110.,
                    format!(
                        "{}   ·   {}",
                        model::count(count),
                        if n == 0 && self.rt.user != 0 {
                            "Профиль Steam"
                        } else if n == 1 && count > 0 {
                            "Библиотека Epic"
                        } else {
                            "Подключения"
                        }
                    ),
                    14.,
                    REG,
                    MUTED,
                ))
                .child(glyph(cw - 38., 38., "external", 17., SOFT));
            d = d.child(click(format!("account-{n}"), row, target, cx).hover(|s| s.bg(rgb(HOVER))));
        }
        let mut y = 459.;
        let mut rare: Vec<_> = games
            .iter()
            .flat_map(|&(i, g)| {
                g.awards.iter().enumerate().filter_map(move |(j, a)| {
                    a.percent.filter(|p| a.earned && *p > 0.).map(|p| (i, j, p))
                })
            })
            .collect();
        rare.sort_by(|a, b| a.2.total_cmp(&b.2));
        if !rare.is_empty() {
            d=d.child(label(0.,y,w,"Редкие достижения Steam",22.,BOLD,WHITE)).child(label(0.,y+30.,w,"Среди полученных достижений в кэше Steam. Процент показывает долю игроков, открывших достижение.",14.,REG,MUTED));
            y += 64.;
            let cols = if w > 1050. { 3 } else { 2 };
            let width = (w + 14.) / cols as f32 - 14.;
            for (k, &(i, j, percent)) in rare.iter().take(6).enumerate() {
                let g = &self.games[i];
                let a = &g.awards[j];
                let image = rect(13., 14., 62., 62.)
                    .bg(rgb(HOVER))
                    .rounded(px(9.))
                    .flex()
                    .items_center()
                    .justify_center();
                let badge = if let Some(p) = &a.image {
                    image.child(art::framed(img(p.clone()), 62., 62., 9.))
                } else if let Some(url) = &a.remote {
                    let tag = art::remote(
                        format!("award-{}-{j}", g.steam),
                        [String::new(), url.clone(), String::new()],
                    );
                    image.child(picture(tag, Small, 62., 62., 9.))
                } else {
                    image.child(icon("trophy", 25., SOFT))
                };
                let tile = rect(
                    (k % cols) as f32 * (width + 14.),
                    y + (k / cols) as f32 * 104.,
                    width,
                    90.,
                )
                .rounded(px(12.))
                .bg(rgb(PANEL))
                .child(badge)
                .child(label(
                    89.,
                    24.,
                    width - 102.,
                    a.name.clone(),
                    15.,
                    MED,
                    WHITE,
                ))
                .child(label(
                    89.,
                    46.,
                    width - 102.,
                    g.title.clone(),
                    13.,
                    REG,
                    SOFT,
                ))
                .child(label(
                    89.,
                    67.,
                    width - 102.,
                    format!("{percent:.1}% игроков"),
                    13.,
                    MED,
                    GREEN,
                ));
                d = d.child(
                    click(format!("rare{k}"), tile, A::Show(D::Trophy(i, j)), cx)
                        .hover(|s| s.bg(rgb(HOVER))),
                );
            }
            y += rare.len().min(6).div_ceil(cols) as f32 * 104. + 32.;
        }
        d = d
            .child(label(
                0.,
                y,
                w - 238.,
                "Больше всего времени",
                22.,
                BOLD,
                WHITE,
            ))
            .child(btn(
                "profile-stats",
                w - 191.,
                y - 20.,
                191.,
                40.,
                "Вся статистика",
                "arrow",
                A::Go(P::Stats),
                cx,
            ));
        let mut top = games;
        top.sort_by_key(|(_, g)| std::cmp::Reverse(g.time));
        y += 47.;
        let cols = (w / 176.).floor().clamp(3., 7.) as usize;
        let cw = (w + 16.) / cols as f32 - 16.;
        for (n, &(i, _)) in top.iter().take(cols).enumerate() {
            d = d.child(self.card(i, n as f32 * (cw + 16.), y, cw, cx));
        }
        (d, y + cw * 1.5 + 100.)
    }
}
