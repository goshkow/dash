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
        } else {
            g.platforms()
                .map(Store::label)
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let col = (w * 0.47).min(w * 0.7 - 160.);
        let mut line = rect(0., y, w, 78.)
            .rounded(px(11.))
            .bg(rgb(PANEL))
            .when(!self.moving_source(i, 10., y + 6.), |el| {
                el.child(
                    rect(10., 6., 44., 66.)
                        .child(poster(g, 44., 66., 6.))
                        .child(self.update_badge(g, 44., 66., 6.)),
                )
            })
            .child(label(70., 27., col - 88., g.title.clone(), 16., MED, WHITE))
            .child(glyph(70., 52., g.store.icon(), 15., MUTED))
            .child(label(93., 52., col - 113., details, 13., REG, MUTED))
            .child(label(col, 27., 155., duration(g.time), 15., MED, WHITE))
            .child(label(col, 52., 155., g.last.clone(), 13., REG, MUTED))
            .child(label(
                w * 0.70,
                27.,
                120.,
                if g.gb == 0 {
                    "-".to_string()
                } else {
                    format!("{} ГБ", g.gb)
                },
                15.,
                MED,
                WHITE,
            ))
            .child(label(
                w * 0.70,
                52.,
                120.,
                if g.installed() {
                    format!("Диск {}", g.drive)
                } else {
                    "Не установлена".into()
                },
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
            line = line.child(btn(
                format!("play{i}"),
                w - 62.,
                17.,
                44.,
                44.,
                "",
                if g.installed() { "play" } else { "download" },
                A::Ui(Cmd::Game(i, GameAction::Launch)),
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
    pub(super) fn person(&self, i: usize, y: f32, w: f32, cx: &mut Cx) -> Div {
        let f = &self.rt.contacts[i];
        let (status, color) = self.contact_status(i);
        let text_width = w - if f.minutes > 0 && w > 570. {
            370.
        } else {
            243.
        };
        let mut item = rect(0., y, w, 78.)
            .bg(rgb(PANEL))
            .rounded(px(13.))
            .child(rect(17., 15., 48., 48.).child(self.avatar(i, 48., true)))
            .child(label(83., 26., text_width, f.name.clone(), 17., MED, WHITE))
            .child(label(83., 51., text_width, status, 14., REG, color))
            .child(glyph(w - 147., 39., f.store.icon(), 19., SOFT))
            .child(label(w - 120., 39., 95., f.store.label(), 14., REG, SOFT))
            .child(glyph(w - 32., 39., "right", 16., MUTED));
        if f.minutes > 0 && w > 570. {
            item = item.child(label(
                w - 282.,
                39.,
                120.,
                format!("{} мин в игре", f.minutes),
                14.,
                REG,
                MUTED,
            ));
        }
        div().child(
            click(format!("buddy{i}"), item, A::Show(D::Friend(i)), cx).hover(|e| e.bg(rgb(HOVER))),
        )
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
                    .child(label(260., y, 205., g.title.clone(), 15., MED, WHITE))
                    .child(
                        rect(480., y - 4., w - 630., 8.)
                            .rounded_full()
                            .bg(rgb(EDGE)),
                    )
                    .child(
                        rect(480., y - 4., (w - 630.) * g.recent as f32 / max as f32, 8.)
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
        d = d
            .child(chart)
            .child(label(0., 338., w, "Больше всего времени", 22., MED, WHITE));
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
        let d = rect(0., 0., w, h).child(label(0., 60., w - 200., title, 33., BOLD, WHITE));
        match self.page {
            P::Settings => self.settings_page(d, w, cx),
            P::Storage => self.storage(d, w, h, cx),
            P::Friends => self.friends(d, w, h, cx),
            P::Stats => self.stats(d, w, h, cx),
            _ => self.library_view(rect(0., 0., w, h), w, h, cx),
        }
    }
}
