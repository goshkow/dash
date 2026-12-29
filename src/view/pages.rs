use super::*;

// Only used for preview accounts without live offers.
pub(super) fn money(cents: u32) -> String {
    format!("{}.{:02} $", cents / 100, cents % 100)
}

impl Launcher {
    pub(super) fn filters(&self, x: f32, y: f32, local: bool, cx: &mut Cx) -> Div {
        let mut d = rect(x, y, if local { 393. } else { 274. }, 38.);
        let mut pos = 0.;
        let (active, set): (Option<Store>, fn(Option<Store>) -> A) = match self.page {
            P::Friends => (self.friends_filter, A::FilterFriends),
            P::Shop => (self.shop_filter, A::StoreFilter),
            _ => (self.filter, A::Source),
        };
        for (i, (f, text, width)) in [
            (None, "Все", 60.),
            (Some(Store::Steam), "Steam", 86.),
            (Some(Store::Epic), "Epic Games", 112.),
            (Some(Store::Local), "Локальные", 111.),
        ]
        .into_iter()
        .enumerate()
        {
            if i == 3 && !local {
                break;
            }
            d = d.child(chip(
                format!("source{i}"),
                pos,
                0.,
                width,
                text,
                active == f,
                set(f),
                cx,
            ));
            pos += width + 8.;
        }
        d
    }
    pub(super) fn game_line(&self, i: usize, y: f32, w: f32, storage: bool, cx: &mut Cx) -> Div {
        div().child(self.row_button(i, y, w, storage, cx))
    }
    pub(super) fn row_button(
        &self,
        i: usize,
        y: f32,
        w: f32,
        storage: bool,
        cx: &mut Cx,
    ) -> Button {
        let g = &self.games[i];
        let details = if storage {
            format!("{}:\\Games\\{}", g.drive, g.title)
        } else if let Some(stage) = self.rt.steam_launch_status(&g.uid) {
            stage.to_owned()
        } else {
            g.platforms()
                .map(Store::label)
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let controls = w - 105.;
        let disk = (w * 0.70).min(controls - 128.);
        let col = (w * 0.47).min(disk - 146.);
        let played = !g.last.is_empty() && g.last != "Нет запусков";
        let time = if g.time == 0 && played {
            g.last_played_label()
        } else {
            duration(g.time)
        };
        let show_date = g.time > 0 && played;
        let installed = if g.installed() {
            format!("Диск {}", g.drive)
        } else {
            "Не установлена".into()
        };
        let mut line = rect(0., y, w, 78.)
            .rounded(px(11.))
            .bg(rgb(PANEL))
            .when(!self.moving_source(i, 10., y + 6.), |el| {
                el.child(
                    rect(10., 6., 44., 66.)
                        .child(library_poster(g, 44., 66., 6.))
                        .child(self.update_badge(g, 44., 66., 6.)),
                )
            })
            .child(label(70., 27., col - 88., g.title.clone(), 16., MED, WHITE))
            .child(glyph(70., 52., g.store.icon(), 15., MUTED))
            .child(label(93., 52., col - 113., details, 13., REG, MUTED))
            .child(label(
                col,
                if show_date { 27. } else { 39. },
                disk - col - 12.,
                time,
                15.,
                MED,
                WHITE,
            ))
            .when(show_date, |row| {
                row.child(label(
                    col,
                    52.,
                    disk - col - 12.,
                    g.last_played_label(),
                    13.,
                    REG,
                    MUTED,
                ))
            })
            .when(g.gb > 0, |row| {
                row.child(label(
                    disk,
                    27.,
                    controls - disk - 8.,
                    format!("{} ГБ", g.gb),
                    15.,
                    MED,
                    WHITE,
                ))
            })
            .child(label(
                disk,
                if g.gb > 0 { 52. } else { 39. },
                controls - disk - 8.,
                installed,
                13.,
                REG,
                MUTED,
            ));
        if storage {
            line = line
                .child(btn(
                    format!("move{i}"),
                    w - 105.,
                    19.,
                    40.,
                    40.,
                    "",
                    "move",
                    A::Show(D::Move(i)),
                    cx,
                ))
                .child(btn(
                    format!("delete{i}"),
                    w - 55.,
                    19.,
                    40.,
                    40.,
                    "",
                    "bin",
                    A::Show(D::Delete(i)),
                    cx,
                ))
        } else {
            line = line
                .child(btn(
                    format!("play{i}"),
                    w - 105.,
                    19.,
                    40.,
                    40.,
                    "",
                    if g.installed() { "play" } else { "download" },
                    A::Ui(Cmd::Game(i, GameAction::Launch)),
                    cx,
                ))
                .child(btn(
                    format!("manage{i}"),
                    w - 55.,
                    19.,
                    40.,
                    40.,
                    "",
                    "more",
                    A::Show(D::Manage(i)),
                    cx,
                ))
        }
        context::contextual(
            click(
                format!("line{i}"),
                line,
                A::Ui(Cmd::Open(i, [10., y + 6. - self.scroll, 44., 66.])),
                cx,
            )
            .hover(|s| s.bg(rgb(HOVER))),
            i,
            cx,
        )
    }
    pub(super) fn person(&self, i: usize, x: f32, y: f32, w: f32, cx: &mut Cx) -> Div {
        let f = &self.rt.contacts[i];
        let (status, color) = self.contact_status(i);
        let compact = w < 530.;
        let provider = w - if compact { 176. } else { 254. };
        let minutes = w > 640. && f.minutes > 0 && f.playing() && !self.blocked(f.app, &f.game);
        let text_width = provider - 98. - if minutes { 134. } else { 0. };
        let mut item = rect(0., 0., w - 148., 78.)
            .rounded(px(13.))
            .child(rect(17., 15., 48., 48.).child(self.avatar(i, 48., true)))
            .child(label(
                83.,
                26.,
                text_width,
                self.friend_label(i),
                17.,
                MED,
                WHITE,
            ))
            .child(label(83., 51., text_width, status, 14., REG, color))
            .child(glyph(provider, 39., f.store.icon(), 19., SOFT))
            .when(!compact, |el| {
                el.child(label(
                    provider + 27.,
                    39.,
                    80.,
                    f.store.label(),
                    14.,
                    REG,
                    SOFT,
                ))
            });
        if minutes {
            item = item.child(label(
                provider - 134.,
                39.,
                120.,
                format!("{} мин в игре", f.minutes),
                14.,
                REG,
                MUTED,
            ));
        }
        rect(x, y, w, 78.)
            .rounded(px(13.))
            .bg(rgb(PANEL))
            .hover(|el| el.bg(rgb(HOVER)))
            .child(self.friend_profile_button(i, item, cx))
            .child(self.friend_quick_controls(i, w - 144., 21., cx))
    }
    fn stats(&self, mut d: Div, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let mut ids: Vec<_> = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| self.public_game(g) && g.time > 0)
            .map(|p| p.0)
            .collect();
        ids.sort_by_key(|&i| std::cmp::Reverse(self.games[i].time));
        let total = ids.iter().map(|&i| self.games[i].time).sum::<u32>();
        let mut chart = panel(0., 103., w, 194., 17.)
            .child(label(
                23.,
                31.,
                w - 40.,
                "За последние 14 дней",
                16.,
                MED,
                SOFT,
            ))
            .child(label(23., 71., w - 40., self.week_time(), 29., BOLD, WHITE))
            .child(label(23., 121., 216., "За всё время", 15., REG, MUTED))
            .child(label(23., 151., 230., duration(total), 20., MED, SOFT));
        if !self.demo {
            let mut active: Vec<_> = ids
                .iter()
                .copied()
                .filter(|i| self.games[*i].recent > 0)
                .collect();
            active.sort_by_key(|i| std::cmp::Reverse(self.games[*i].recent));
            let max = active.first().map_or(1, |i| self.games[*i].recent);
            let bar_x = (w * 0.56).clamp(411., 480.);
            let bar_w = w - bar_x - 150.;
            if active.is_empty() {
                chart = chart.child(label(
                    254.,
                    94.,
                    w - 288.,
                    "Пока нет данных о недавних играх",
                    16.,
                    MED,
                    SOFT,
                ));
            }
            for (n, i) in active.into_iter().take(4).enumerate() {
                let g = &self.games[i];
                let y = 34. + n as f32 * 42.;
                chart = chart
                    .child(label(
                        260.,
                        y,
                        bar_x - 275.,
                        g.title.clone(),
                        15.,
                        MED,
                        WHITE,
                    ))
                    .child(rect(bar_x, y - 4., bar_w, 8.).rounded_full().bg(rgb(EDGE)))
                    .child(
                        rect(bar_x, y - 4., bar_w * g.recent as f32 / max as f32, 8.)
                            .rounded_full()
                            .bg(rgb(BRIGHT)),
                    )
                    .child(
                        label(w - 132., y, 111., duration(g.recent), 14., MED, SOFT)
                            .text_align(TextAlign::Right),
                    );
            }
        } else {
            let bar = (w - 295.) / 14.;
            for (n, val) in [5, 2, 7, 3, 11, 15, 4, 0, 9, 13, 6, 8, 7, 10]
                .into_iter()
                .enumerate()
            {
                let bh = val as f32 * 8. + 2.;
                let x = 262. + n as f32 * bar;
                chart = chart
                    .child(
                        rect(x, 144. - bh, bar * 0.6, bh)
                            .rounded(px(5.))
                            .bg(rgb(if n == 13 { 0xf1f1f1 } else { 0x999999 })),
                    )
                    .child(
                        label(x, 164., bar * 0.6, format!("{}", n + 1), 12., MED, MUTED)
                            .text_align(TextAlign::Center),
                    );
            }
        }
        d = d.child(chart);
        if ids.is_empty() {
            return (d, h);
        }
        d = d.child(label(0., 338., w, "Больше всего времени", 22., BOLD, WHITE));
        let mut y = 375.;
        for i in ids {
            if y + 86. > self.scroll && y < h + self.scroll + 28. {
                d = d.child(self.game_line(i, y, w, false, cx));
            }
            y += 86.;
        }
        (d, y + 32.)
    }
    pub(super) fn other(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let title = match self.page {
            P::Settings => "Настройки",
            P::Shop => "Магазин",
            P::Friends => "Друзья",
            P::Stats => "Статистика",
            P::Storage => "Хранилище",
            _ => "Библиотека",
        };
        let inset = if self.page == P::Storage { 58. } else { 0. };
        let mut d = rect(0., 0., w, h).child(label(
            inset,
            60.,
            w - inset - 182.,
            title,
            if w < 640. { 27. } else { 33. },
            BOLD,
            WHITE,
        ));
        if self.page == P::Settings {
            d = d.child(btn(
                "settings-storage",
                w - 164.,
                40.,
                164.,
                41.,
                "Хранилище",
                "disk",
                A::Go(P::Storage),
                cx,
            ));
        } else if self.page == P::Storage {
            d = d.child(btn(
                "storage-back",
                0.,
                40.,
                42.,
                41.,
                "",
                "left",
                A::Back,
                cx,
            ));
        }
        match self.page {
            P::Settings => self.settings_page(d, w, cx),
            P::Storage => self.storage(d, w, h, cx),
            P::Friends => self.friends(d, w, h, cx),
            _ => self.stats(d, w, h, cx),
        }
    }
}
