//! Read-only Welcome cards. Focus, activation and the animated frame belong
//! to the hub. Images and every edge-to-edge wash have their own corner mask.
use super::*;
use crate::couch::hub::Widget;
mod data;

struct Tile {
    w: f32,
    h: f32,
    s: f32,
    color: u32,
}

impl Tile {
    fn body(&self) -> Div {
        rect(20. * self.s, 54. * self.s, self.w, self.h)
    }

    fn empty(&self, title: &'static str, detail: &'static str) -> Div {
        let Self { w, h, s, .. } = *self;
        self.body()
            .child(label(0., h * 0.43, w, title, 22. * s, MED, WHITE))
            .child(label(
                0.,
                h * 0.43 + 29. * s,
                w,
                detail,
                15. * s,
                REG,
                SILVER,
            ))
    }

    fn title(&self, x: f32, y: f32, value: &str) -> Div {
        let s = self.s;
        rect(x, y, self.w - x, 52. * s)
            .line_clamp(2)
            .overflow_hidden()
            .font_weight(BOLD)
            .text_size(px(20. * s))
            .line_height(px(25. * s))
            .text_color(rgb(WHITE))
            .child(display_text(value.to_owned()))
    }

    fn counter(&self, count: usize) -> Div {
        label(
            self.w - 62. * self.s,
            -26. * self.s,
            62. * self.s,
            count.to_string(),
            17. * self.s,
            BOLD,
            self.color,
        )
        .text_align(TextAlign::Right)
    }

    fn artwork(&self, art: Img) -> Div {
        let Self { w, h, s, .. } = *self;
        let (width, height) = (w + 40. * s, h + 72. * s);
        let radius = px(18. * s);
        rect(0., 0., width, height)
            .child(art.rounded(radius))
            .child(fade(width, height, 180., 0x070b13db, 0x070b1300, 0.42).rounded(radius))
            .child(fade(width, height, 0., 0x070b13fa, 0x070b1329, 0.80).rounded(radius))
    }

    fn friends(&self, app: &Launcher) -> Div {
        let Self { w, h, s, color } = *self;
        let mut online = 0usize;
        let mut playing = 0usize;
        let mut first = None;
        let mut node = self.body();
        let side = 48. * s;
        for (i, friend) in app.rt.contacts.iter().enumerate() {
            if !friend.availability.online() {
                continue;
            }
            first.get_or_insert(i);
            if online < 5 {
                let x = online as f32 * 42. * s;
                let avatar = rect(x, h - side, side, side)
                    .rounded_full()
                    .bg(rgb(NIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(app.avatar(i, side - 4. * s, false));
                node = node.child(avatar);
            }
            online += 1;
            playing += usize::from(friend.playing() && !app.blocked(friend.app, &friend.game));
        }
        let Some(first) = first else {
            return self.empty("Никого в сети", "Перейдите к списку друзей");
        };
        let note = if playing != 0 {
            format!("В игре · {playing}")
        } else {
            app.friend_label(first)
        };
        let next = 224. * s;
        node.child(label(
            0.,
            25. * s,
            w * 0.61,
            format!("{online} в сети"),
            29. * s,
            MED,
            WHITE,
        ))
        .child(
            label(w * 0.61, 26. * s, w * 0.39, note, 16. * s, MED, color)
                .text_align(TextAlign::Right),
        )
        .when(online > 5, |d| {
            d.child(label(
                next,
                h - side * 0.5,
                w - next,
                format!("+{}", online - 5),
                18. * s,
                MED,
                SILVER,
            ))
        })
    }

    fn recent(&self, app: &Launcher) -> Div {
        let Some(i) = app.hub_recent_game() else {
            return self.empty("Нет недавних игр", "Выберите игру в библиотеке");
        };
        let g = &app.games[i];
        let Self { w, h, s, color } = *self;
        let cover = (h * 2. / 3.).min(w * 0.32);
        let x = cover + 17. * s;
        let art = rect(0., 0., cover, h)
            .rounded(px(11. * s))
            .bg(rgba(0xffffff12))
            .flex()
            .items_center()
            .justify_center();
        let key = g.library_art(Cover);
        let art = if local_art_fallback(g, Cover) {
            let side = cover.min(h) * 0.75;
            art.bg(rgb(NIGHT)).child(local_game_icon(g, side, side * 0.18))
        } else if key != "custom" {
            art.child(picture(key, Cover, cover, h, 11. * s))
        } else {
            art.child(game_glyph(personal_icon(g), 35. * s, SILVER))
        };
        let last = if let Some(stage) = app.rt.steam_launch_status(&g.uid) {
            stage.to_owned()
        } else if app.is_playing(g) {
            "Сейчас в игре".to_owned()
        } else if g.stamp != 0 {
            library::age(g.stamp)
        } else if !g.last.is_empty() && g.last != "Нет запусков" {
            g.last.clone()
        } else {
            g.store.label().to_owned()
        };
        let mut body = self
            .body()
            .child(art)
            .child(self.title(x, 2. * s, &g.title));
        if let Some(time) = play_time(g.time) {
            body = body.child(label(x, h - 43. * s, w - x, time, 21. * s, MED, color));
        }
        body.child(glyph(x, h - 14. * s, g.store.icon(), 16. * s, SILVER))
            .child(label(
                x + 23. * s,
                h - 14. * s,
                w - x - 23. * s,
                last,
                15. * s,
                REG,
                SILVER,
            ))
    }

    fn updates(&self, app: &Launcher) -> Div {
        let Some(i) = app.hub_transfer_index() else {
            return self.empty("Очередь пуста", "Здесь будет виден ход загрузки");
        };
        let t = &app.rt.transfers[i];
        let Self { w, h, s, .. } = *self;
        let accent = transfer::accent(t.phase);
        let progress = transfer::fraction(t).filter(|_| !app.transfer_pending(t));
        let phase_w = if progress.is_some() { w - 84. * s } else { w };
        let mut body = self
            .body()
            .child(label(0., 16. * s, w, t.title.clone(), 21. * s, BOLD, WHITE))
            .child(label(
                0.,
                h - 67. * s,
                phase_w,
                app.couch_transfer_label(t),
                16. * s,
                MED,
                accent,
            ));
        if let Some(value) = progress {
            body = body
                .child(
                    label(
                        phase_w,
                        h - 67. * s,
                        w - phase_w,
                        transfer::percentage(t, value),
                        17. * s,
                        MED,
                        WHITE,
                    )
                    .text_align(TextAlign::Right),
                )
                .child(
                    rect(0., h - 44. * s, w, 7. * s)
                        .rounded_full()
                        .bg(rgba(0xffffff22)),
                )
                .child(
                    rect(0., h - 44. * s, w * value.clamp(0., 1.), 7. * s)
                        .rounded_full()
                        .bg(rgb(accent)),
                );
        }
        if let Some(detail) = app.couch_transfer_detail(t) {
            body = body.child(label(0., h - 12. * s, w, detail, 15. * s, REG, SILVER));
        }
        body
    }

    fn storage(&self, app: &Launcher) -> Div {
        if !app.demo && app.rt.drives.is_empty() {
            return self.empty("Диски не найдены", "Проверьте папки библиотеки");
        }
        let Self { w, h, s, color } = *self;
        let [total, other, free] = app.disk_info('*');
        let games = total.saturating_sub(other + free);
        let parts = [
            ("Игры", games, color),
            ("Другое", other, 0xb69ce8),
            ("Свободно", free, 0x9caabb),
        ];
        let mut body = self.body().child(label(
            0.,
            16. * s,
            w,
            format!("{total} ГБ на дисках"),
            23. * s,
            MED,
            WHITE,
        ));
        let mut used = 0;
        for (i, (title, amount, tint)) in parts.into_iter().enumerate() {
            let x = i as f32 * w / 3.;
            let share = |size| w * size as f32 / total.max(1) as f32;
            let start = share(used);
            used += amount;
            let end = share(used).min(w);
            if end > start {
                let gap = if end < w {
                    (2. * s).min((end - start) * 0.25)
                } else {
                    0.
                };
                body = body.child(
                    rect(start, h * 0.37, end - start - gap, 11. * s)
                        .rounded(px(3. * s))
                        .bg(rgb(tint)),
                );
            }
            body = body
                .child(label(x, h - 38. * s, w / 3., title, 14. * s, MED, tint))
                .child(label(
                    x,
                    h - 13. * s,
                    w / 3.,
                    format!("{amount} ГБ"),
                    17. * s,
                    MED,
                    WHITE,
                ));
        }
        body
    }

    fn awards(&self, app: &Launcher) -> Div {
        let Some(i) = app.hub_awards_game() else {
            return self.empty("Пока нет данных", "Откройте достижения в игре");
        };
        let Self { w, h, s, color } = *self;
        let rows = app.active_awards(i);
        let unlocked = rows.iter().filter(|a| a.earned).count();
        let Some((earned, total)) =
            crate::view::awards::progress(app.active_trophies(i), unlocked, rows.len())
        else {
            return self.empty("Пока нет данных", "Откройте достижения в игре");
        };
        let side = (100. * s).min(h);
        let x = side + 19. * s;
        self.body()
            .child(
                rect(0., (h - side) * 0.5, side, side)
                    .child(personal::completion(side, earned, total)),
            )
            .child(self.title(x, h * 0.5 - 45. * s, &app.games[i].title))
            .child(label(
                x,
                h * 0.5 + 32. * s,
                w - x,
                format!("{earned} из {total}"),
                23. * s,
                MED,
                color,
            ))
    }

    fn wishlist(&self, app: &Launcher) -> Div {
        let count = app.rt.couch.hub.wish_count;
        let Some(entry) = app.hub_wish() else {
            let steam = &app.rt.wishlist;
            let (_, busy, failed) = app.epic_wish_status();
            return if busy || steam.busy || steam.pending() {
                self.empty("Обновляем список…", "Получаем данные из магазинов")
            } else if failed || steam.failed {
                self.empty(
                    "Нет связи с магазином",
                    "Откройте список и повторите запрос",
                )
            } else if count == 0 {
                self.empty("Список пуст", "Добавляйте игры из магазина")
            } else {
                self.empty("Игры в желаемом", "Откройте список для просмотра")
                    .child(self.counter(count))
            };
        };
        let Self { w, h, s, color } = *self;
        let (store, name) = match (entry.game.steam != 0, entry.game.epic) {
            (true, true) => (Store::Steam, "Steam и Epic Games"),
            (true, false) => (Store::Steam, "Steam"),
            _ => (Store::Epic, "Epic Games"),
        };
        let mut node = self.body().child(self.counter(count));
        let x = if let Some(key) = entry.art.filter(|&k| k != "custom") {
            let width = w * 0.42;
            let height = (width * 0.68).min(h);
            node = node.child(rect(0., (h - height) * 0.5, width, height).child(picture(
                key,
                Small,
                width,
                height,
                10. * s,
            )));
            width + 15. * s
        } else {
            0.
        };
        node.child(self.title(x, h * 0.5 - 41. * s, &entry.game.title))
            .child(glyph(x, h * 0.5 + 32. * s, store.icon(), 16. * s, color))
            .child(label(
                x + 22. * s,
                h * 0.5 + 32. * s,
                w - x - 22. * s,
                name,
                15. * s,
                MED,
                color,
            ))
    }

    fn story(&self, app: &Launcher) -> Div {
        let Some(i) = app.hub_story_game() else {
            if app.rt.prefs.hide_library_news {
                return self.empty("Новости отключены", "Включите их в настройках библиотеки");
            }
            return self.empty("Пока нет новостей", "Здесь появятся объявления об играх");
        };
        let game = &app.games[i];
        let story = &app.rt.feed[&game.uid];
        let Self { w, h, s, .. } = *self;
        let (width, height) = (w + 40. * s, h + 72. * s);
        let key = game.library_art(Small);
        let tile = if let Some(path) = &story.image {
            self.artwork(art::framed(img(path.clone()), width, height, 18. * s))
        } else if key != "custom" && !local_art_fallback(game, Small) {
            self.artwork(picture(key, Small, width, height, 18. * s))
        } else {
            rect(0., 0., width, height).rounded(px(18. * s)).bg(rgb(NIGHT))
        };
        let source = if story.date.is_empty() {
            game.title.clone()
        } else {
            format!("{} · {}", game.title, story.date)
        };
        tile.child(
            self.body()
                .child(self.title(0., h - 80. * s, &story.title))
                .child(label(0., h - 11. * s, w, source, 15. * s, MED, WHITE)),
        )
    }

    fn deals(&self, app: &Launcher, cx: &Cx) -> Div {
        let shop = app.rt.shop.as_ref();
        let Some(((store, offer), shop)) = app.hub_deal().zip(shop) else {
            if shop.is_none_or(|shop| shop.region != app.region || !shop.complete) {
                return self.empty("Обновляем цены…", "Здесь появятся скидки на игры");
            }
            return self.empty("Нет активных скидок", "Смотрите предложения в магазине");
        };
        let Self { w, h, s, .. } = *self;
        let quote = crate::view::browse::bound_quote(app, shop, offer, store == Store::Epic, &offer.cost);
        self.artwork(picture(
            offer.cover,
            Small,
            w + 40. * s,
            h + 72. * s,
            18. * s,
        ))
        .child(
            self.body()
                .child(label(
                    0.,
                    h - 68. * s,
                    w,
                    offer.name.clone(),
                    22. * s,
                    BOLD,
                    WHITE,
                ))
                .child(
                    rect(0., h - 45. * s, w, 45. * s)
                        .child(storefront::quote_line(quote, Some(store), w, 1.12 * s, false, cx)),
                ),
        )
    }

    fn gallery(&self, app: &Launcher) -> Div {
        let Some(batch) = app.hub_gallery() else {
            return self.empty("Нет снимков", "Здесь будут ваши кадры из игр");
        };
        let Self { w, h, s, .. } = *self;
        let count = batch.rows.len().min(3);
        let gap = 6. * s;
        let wide = match count {
            1 => w,
            2 => (w - gap) * 0.5,
            _ => w * 0.63,
        };
        let mut node = self.body().child(self.counter(batch.total));
        for (i, photo) in batch.rows.iter().take(count).enumerate() {
            let (x, y, width, height) = if i == 0 {
                (0., 0., wide, h)
            } else {
                let height = if count == 3 { (h - gap) * 0.5 } else { h };
                (
                    wide + gap,
                    (i - 1) as f32 * (height + gap),
                    w - wide - gap,
                    height,
                )
            };
            let r = 9. * s;
            let thumb = if app.demo {
                picture("cyberpunk", [News(1), News(0), Hero][i], width, height, r)
            } else {
                crate::captures::thumbnail(photo, width, height, r)
            };
            node = node.child(
                rect(x, y, width, height)
                    .rounded(px(r))
                    .bg(rgba(0xffffff12))
                    .child(thumb),
            );
        }
        node
    }
}

impl Launcher {
    pub(super) fn hub_tile(
        &self,
        widget: Widget,
        w: f32,
        h: f32,
        s: f32,
        focused: bool,
        cx: &mut Cx,
    ) -> Div {
        let s = s.min(w / 330.).min(h / 190.);
        let color = match widget {
            Widget::Friends => 0x86e5be,
            Widget::Recent => ICE,
            Widget::Updates => 0x95d3ff,
            Widget::Storage => 0x73c7ff,
            Widget::Awards => 0xffd48c,
            Widget::Wishlist => 0xffb3c9,
            Widget::News => WHITE,
            Widget::Deals => 0xbde9a6,
            Widget::Gallery => 0xcbbcff,
        };
        let tile = Tile {
            w: w - 40. * s,
            h: h - 72. * s,
            s,
            color,
        };
        let body = match widget {
            Widget::Friends => tile.friends(self),
            Widget::Recent => tile.recent(self),
            Widget::Updates => tile.updates(self),
            Widget::Storage => tile.storage(self),
            Widget::Awards => tile.awards(self),
            Widget::Wishlist => tile.wishlist(self),
            Widget::News => tile.story(self),
            Widget::Deals => tile.deals(self, cx),
            Widget::Gallery => tile.gallery(self),
        };
        let radius = px(18. * s);
        let alpha = if focused { 0x2d } else { 0x16 };
        let count = matches!(widget, Widget::Gallery | Widget::Wishlist);
        rect(0., 0., w, h)
            .rounded(radius)
            .overflow_hidden()
            .bg(rgba(0x0b101bd6))
            .child(fade(w, h, 145., (color << 8) | alpha, 0x0b101b00, 0.83).rounded(radius))
            .child(body)
            .child(glyph(20. * s, 28. * s, widget.icon(), 20. * s, color))
            .child(label(
                49. * s,
                28. * s,
                w - if count { 139. * s } else { 69. * s },
                widget.title(),
                18. * s,
                MED,
                WHITE,
            ))
    }
}
