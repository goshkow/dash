use super::*;
use crate::inventory::{market::Status, Action, Picker, State, COMMUNITY, PER_VIEW};
use dash_cm::econ::Item;

fn act(a: Action) -> A {
    A::Ui(Cmd::Inventory(a))
}
fn field(s: &State, x: f32, y: f32, w: f32, hint: &'static str, cx: &mut Cx) -> Div {
    let value = if s.query.is_empty() {
        hint.to_owned()
    } else {
        s.query.clone()
    };
    let text = if s.query.is_empty() { MUTED } else { WHITE };
    let d = rect(x, y, w, 40.)
        .rounded(px(11.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(if s.typing { SOFT } else { EDGE }))
        .child(glyph(14., 19., "search", 17., SOFT))
        .child(label(42., 19., w - 79., value, 14., REG, text));
    let mut group =
        div().child(click("inventory-search", d, act(Action::Search), cx).cursor_text());
    if !s.query.is_empty() {
        group = group.child(
            click(
                "inventory-clear",
                rect(x + w - 37., y + 4., 32., 32.)
                    .rounded_full()
                    .child(glyph(8., 16., "x", 16., SOFT)),
                act(Action::Clear),
                cx,
            )
            .hover(|s| s.bg(rgb(HOVER))),
        );
    }
    group
}
fn action_row(
    id: &str,
    x: f32,
    y: f32,
    w: f32,
    symbol: &'static str,
    text: &str,
    action: Action,
    cx: &mut Cx,
) -> Button {
    click(
        id.to_owned(),
        rect(x, y, w, 40.)
            .rounded(px(11.))
            .bg(rgb(HOVER))
            .child(glyph(12., 20., symbol, 17., WHITE))
            .child(label(39., 20., w - 74., text.to_owned(), 14., MED, WHITE))
            .child(glyph(w - 27., 20., "down", 14., SOFT)),
        act(action),
        cx,
    )
    .hover(|s| s.bg(rgb(0x393939)))
}

impl Launcher {
    fn inventory_pick_list(&self, mut d: Div, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let s = &self.rt.inventory;
        let accounts = s.picker == Picker::Account;
        let caption = if accounts {
            "Аккаунты Steam"
        } else {
            "Игры и сообщество"
        };
        d = d.child(label(0., 126., w * 0.50, caption, 20., BOLD, WHITE));
        let mut y = 160.;
        if !accounts {
            d=d.child(field(s,w*0.5,106.,w*0.5,"Найти игру",cx))
                .child(label(0.,173.,w,"Список игр вашей библиотеки и популярных инвентарей. Набор предметов зависит от игры.",14.,REG,MUTED));
            y = 201.;
        }
        let mut entries = Vec::new();
        if accounts {
            for u in self.rt.all_steam().filter(|u| u.connected()) {
                let name = if u.name.trim().is_empty() {
                    format!("Steam · {}", u.id.unwrap_or_default())
                } else {
                    u.name.clone()
                };
                entries.push((
                    name,
                    Action::Owner(u.generation),
                    self.inventory_owner()
                        .is_some_and(|o| o.generation == u.generation),
                    None,
                ));
            }
        } else {
            let query = s.query.trim().to_lowercase();
            for (id, name) in self.inventory_games() {
                if !query.is_empty() && !name.to_lowercase().contains(&query) {
                    continue;
                }
                let key = self
                    .games
                    .iter()
                    .find(|g| g.steam == id && !self.hidden(g))
                    .map(|g| g.library_art(Small));
                entries.push((name, Action::Game(id), s.app == id, key));
            }
        }
        if entries.is_empty() {
            d = d.child(label(0., y + 25., w, "Нет совпадений", 16., REG, MUTED));
        }
        let cols = if w > 960. { 3 } else { 2 };
        let cw = (w + 12.) / cols as f32 - 12.;
        let full = y + (entries.len().div_ceil(cols) as f32) * 76. + 30.;
        let from = (((self.scroll - y) / 76.).max(0.) as usize).saturating_sub(1) * cols;
        let visible = (h / 76.).ceil() as usize + 3;
        for (i, (name, action, active, key)) in entries
            .into_iter()
            .enumerate()
            .skip(from)
            .take(visible * cols)
        {
            let mut item = rect(
                (i % cols) as f32 * (cw + 12.),
                y + (i / cols) as f32 * 76.,
                cw,
                65.,
            )
            .bg(rgb(if active { 0x333333 } else { PANEL }))
            .rounded(px(12.))
            .child(label(66., 32., cw - 108., name, 15., MED, WHITE))
            .child(glyph(
                cw - 30.,
                32.,
                if active { "check" } else { "right" },
                16.,
                if active { WHITE } else { MUTED },
            ));
            item = if let Some(key) = key {
                item.child(rect(11., 11., 43., 43.).child(picture(key, Small, 43., 43., 8.)))
            } else {
                item.child(
                    rect(11., 11., 43., 43.)
                        .rounded(px(9.))
                        .bg(rgb(EDGE))
                        .child(glyph(
                            11.,
                            21.,
                            if accounts { "person" } else { "steam" },
                            21.,
                            SOFT,
                        )),
                )
            };
            d = d.child(
                click(format!("inventory-group-{i}"), item, act(action), cx)
                    .hover(|s| s.bg(rgb(HOVER))),
            );
        }
        (d, full.max(h))
    }

    fn item_art(&self, item: &Item, w: f32, h: f32) -> Div {
        let color = item.color.unwrap_or(0x71879f);
        let mut d = rect(0., 0., w, h)
            .rounded(px(11.))
            .overflow_hidden()
            .bg(rgb(0x232323))
            .child(fade(
                w,
                h,
                18.,
                (color << 8) | 0x38,
                (color << 8) | 0x03,
                1.,
            ));
        #[cfg(any(test, feature = "previews"))]
        if let Some(g) = self.games.iter().find(|g| g.key == item.icon) {
            let height = (h * 0.80).min(w * 1.1);
            let width = height / 1.5;
            return d.child(
                rect((w - width) * 0.5, (h - height) * 0.5, width, height)
                    .shadow_md()
                    .child(picture(g.key, Cover, width, height, 5.)),
            );
        }
        if item.icon.is_empty() {
            d = d.child(glyph(w * 0.5 - 13., h * 0.5, "grid", 26., MUTED));
        } else {
            d = d.child(
                rect(w * 0.07, h * 0.07, w * 0.86, h * 0.86).child(art::item_icon(
                    item.icon.clone(),
                    w * 0.86,
                    h * 0.86,
                )),
            );
        }
        d
    }

    fn inventory_market(
        &self,
        item: &Item,
        user: &crate::accounts::Steam,
        y: f32,
        w: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let s = &self.rt.inventory;
        let mut d = div().child(rect(18., y, w, 1.).bg(rgb(EDGE))).child(
            click(
                "inventory-listing",
                rect(11., y + 4., w + 14., 34.)
                    .rounded(px(8.))
                    .child(label(7., 17., w - 24., "Площадка Steam", 14., MED, WHITE))
                    .child(glyph(w - 9., 17., "external", 15., SOFT)),
                act(Action::Listing(s.ticket, item.asset)),
                cx,
            )
            .hover(|el| el.bg(rgb(HOVER))),
        );
        let mut at = y + 41.;
        let status = s.market_status(item, user);
        match status {
            Status::Ready | Status::Failed => {
                if matches!(status, Status::Failed) {
                    d = d.child(label(18., at + 10., w, "Цены недоступны", 14., REG, SOFT));
                    at += 26.;
                }
                d = d.child(btn(
                    "inventory-quote",
                    18.,
                    at,
                    w,
                    35.,
                    if matches!(status, Status::Failed) {
                        "Повторить"
                    } else {
                        "Узнать цену"
                    },
                    "",
                    act(Action::Quote(s.ticket, item.asset)),
                    cx,
                ));
                at += 35.;
            }
            Status::Loaded(quote) => {
                let top = at;
                for (title, value, split) in [
                    ("Минимум", &quote.lowest_price, 77.),
                    ("Медиана", &quote.median_price, 77.),
                    ("Продажи за 24 ч", &quote.volume, 113.),
                ] {
                    let Some(value) = value else {
                        continue;
                    };
                    d = d.child(label(18., at + 11., split, title, 14., REG, SOFT));
                    // A long price must keep its currency suffix on compact screens.
                    let inset = if product_page::lines(value, w - split, 14., MED, cx) > 1 {
                        at += 20.;
                        0.
                    } else {
                        split
                    };
                    d = d.child(
                        label(
                            18. + inset,
                            at + 11.,
                            w - inset,
                            value.clone(),
                            14.,
                            MED,
                            WHITE,
                        )
                        .text_align(TextAlign::Right),
                    );
                    at += 25.;
                }
                if at == top {
                    d = d.child(label(18., at + 11., w, "Пока нет данных", 14., REG, MUTED));
                    at += 25.;
                }
            }
            other => {
                let text = match other {
                    Status::Loading => "Загружаем цены…",
                    Status::Waiting => "Ожидаем ответа Steam…",
                    _ => "Валюта не подтверждена",
                };
                d = d.child(label(18., at + 11., w, text, 14., REG, MUTED));
                at += 25.;
            }
        }
        at += 11.;
        (d.child(rect(18., at, w, 1.).bg(rgb(EDGE))), at + 8.)
    }

    fn inventory_detail(
        &self,
        item: &Item,
        user: &crate::accounts::Steam,
        x: f32,
        y: f32,
        w: f32,
        height: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let market = item.marketable && item.market_hash_name.is_some();
        let photo = if market {
            (height * 0.29).clamp(100., 204.)
        } else {
            (height * 0.39).clamp(135., 270.)
        };
        let width = w - 36.;
        let mut inner = div().child(self.item_art(item, w, photo));
        let mut at = photo + 16.;
        let title = product_page::lines(&item.name, width, 20., BOLD, cx).clamp(1, 5);
        inner = inner.child(rect(18., at, width, 26. * title as f32).child(
            product_page::paragraph(&item.name, width, 20., 26., title, WHITE).font_weight(BOLD),
        ));
        at += title as f32 * 26. + 6.;
        let meta = [&item.kind, &item.quality]
            .into_iter()
            .filter(|v| !v.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ");
        if !meta.is_empty() {
            let lines = product_page::lines(&meta, width, 14., MED, cx).clamp(1, 3);
            inner = inner.child(
                rect(18., at, width, 20. * lines as f32)
                    .child(product_page::paragraph(&meta, width, 14., 20., lines, SOFT)),
            );
            at += 20. * lines as f32 + 8.;
        }
        if market {
            let (summary, next) = self.inventory_market(item, user, at + 4., width, cx);
            inner = inner.child(summary);
            at = next;
        }
        if item.amount > 1 {
            inner = inner
                .child(label(
                    18.,
                    at + 15.,
                    width - 74.,
                    "Количество",
                    14.,
                    REG,
                    SOFT,
                ))
                .child(
                    label(
                        w - 92.,
                        at + 15.,
                        74.,
                        item.amount.to_string(),
                        14.,
                        MED,
                        WHITE,
                    )
                    .text_align(TextAlign::Right),
                );
            at += 31.;
        }
        for (text, available) in [
            ("Обмен", item.tradable),
            ("Площадка Steam", item.marketable),
        ]
        .into_iter()
        .take(if market { 1 } else { 2 })
        {
            inner = inner
                .child(label(18., at + 15., width - 55., text, 14., REG, SOFT))
                .child(
                    label(
                        w - 70.,
                        at + 15.,
                        52.,
                        if available { "Да" } else { "Нет" },
                        14.,
                        MED,
                        if available { GREEN } else { MUTED },
                    )
                    .text_align(TextAlign::Right),
                );
            at += 31.;
        }
        for (text, col) in [(&item.description, SOFT), (&item.tags.join("  ·  "), MUTED)] {
            if text.trim().is_empty() {
                continue;
            }
            let lines = product_page::lines(text, width, 14., REG, cx).clamp(1, 100);
            at += 14.;
            inner = inner.child(
                rect(18., at, width, lines as f32 * 20.)
                    .child(product_page::paragraph(text, width, 14., 20., lines, col)),
            );
            at += 20. * lines as f32;
        }
        let full = (at + 19.).max(height);
        (
            panel(x, y, w, full, 15.).overflow_hidden().child(inner),
            full,
        )
    }

    pub(super) fn inventory_page(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let s = &self.rt.inventory;
        let mut d = rect(0., 0., w, h)
            .child(btn(
                "inventory-back",
                0.,
                40.,
                40.,
                40.,
                "",
                "back",
                A::Back,
                cx,
            ))
            .child(label(
                55.,
                60.,
                w - 230.,
                "Инвентарь",
                if w < 670. { 24. } else { 29. },
                BOLD,
                WHITE,
            ));
        let Some(user) = self.inventory_owner().filter(|_| self.inventory_valid()) else {
            let top = (h * 0.34).max(130.);
            let action = if self.rt.all_steam().any(|u| u.connected()) {
                ("Обновить", act(Action::Reload))
            } else {
                ("Подключения", A::Show(D::Players))
            };
            return (
                d.child(glyph(w / 2. - 19., top, "steam", 38., SOFT))
                    .child(
                        label(
                            0.,
                            top + 55.,
                            w,
                            "Подключите Steam для просмотра инвентаря",
                            18.,
                            MED,
                            WHITE,
                        )
                        .text_align(TextAlign::Center),
                    )
                    .child(btn(
                        "inventory-login",
                        w / 2. - 88.,
                        top + 93.,
                        176.,
                        42.,
                        action.0,
                        "",
                        action.1,
                        cx,
                    )),
                h.max(top + 180.),
            );
        };
        let owner = if user.name.is_empty() {
            "Steam"
        } else {
            &user.name
        };
        d = d.child(action_row(
            "inventory-user",
            w - 164.,
            40.,
            164.,
            "steam",
            owner,
            Action::Choose(Picker::Account),
            cx,
        ));
        if s.picker != Picker::Closed {
            return self.inventory_pick_list(d, w, h, cx);
        }
        let caption = if s.app == COMMUNITY {
            "Сообщество Steam".to_owned()
        } else {
            user.games
                .as_ref()
                .and_then(|v| v.iter().find(|x| x.appid == s.app))
                .map(|g| g.name.clone())
                .or_else(|| {
                    self.inventory_games()
                        .into_iter()
                        .find(|(id, _)| *id == s.app)
                        .map(|(_, n)| n)
                })
                .unwrap_or_default()
        };
        let section = (w * 0.34).clamp(201., 313.);
        let refresh = 104.;
        d = d
            .child(action_row(
                "inventory-game",
                0.,
                108.,
                section,
                if s.app == COMMUNITY { "steam" } else { "game" },
                &caption,
                Action::Choose(Picker::Game),
                cx,
            ))
            .child(field(
                s,
                section + 11.,
                108.,
                w - section - refresh - 22.,
                if w < 730. {
                    "Поиск"
                } else {
                    "Поиск в загруженных предметах"
                },
                cx,
            ))
            .child(
                btn(
                    "inventory-update",
                    w - refresh,
                    108.,
                    refresh,
                    40.,
                    if s.busy {
                        "Загрузка"
                    } else {
                        "Обновить"
                    },
                    "",
                    act(Action::Reload),
                    cx,
                )
                .opacity(if s.busy { 0.6 } else { 1. }),
            );
        let rows = self.inventory_rows();
        let narrow = w < 665.;
        let tabs = if narrow {
            [(65., "Все"), (95., "Обмен"), (121., "Площадка")]
        } else {
            [(63., "Все"), (121., "Для обмена"), (169., "Для продажи")]
        };
        let mut x = 0.;
        for (n, (tw, title)) in tabs.into_iter().enumerate() {
            d = d.child(chip(
                format!("inventory-filter-{n}"),
                x,
                174.,
                tw,
                title,
                s.filter == n,
                act(Action::Filter(n)),
                cx,
            ));
            x += tw + 8.;
        }
        if !s.items.is_empty() {
            d = d.child(
                label(x, 192., w - x, s.summary(rows.len()), 14., REG, MUTED)
                    .text_align(TextAlign::Right),
            );
        }
        let top = 232.;
        if rows.is_empty() {
            let reason = s.error.unwrap_or(if s.busy {
                "Загружаем предметы"
            } else if s.items.is_empty() {
                "В этом инвентаре нет предметов"
            } else {
                "Подходящих предметов нет"
            });
            let center = top + ((h - top) * 0.4).max(100.);
            d = d
                .child(glyph(
                    w / 2. - 17.,
                    center - 35.,
                    if s.error.is_some() { "info" } else { "grid" },
                    34.,
                    MUTED,
                ))
                .child(
                    label(10., center + 13., w - 20., reason, 17., MED, SOFT)
                        .text_align(TextAlign::Center),
                );
            if s.more() && !s.busy {
                d = d.child(btn(
                    "inventory-more",
                    w / 2. - 92.,
                    center + 48.,
                    184.,
                    40.,
                    "Загрузить ещё",
                    "down",
                    act(Action::Fetch),
                    cx,
                ));
            }
            return (d, h.max(center + 125.));
        }

        let cols = if narrow { 3 } else { 4 };
        let gap = if narrow { 8. } else { 11. };
        let split = if narrow { 14. } else { 22. };
        let left = (w * 0.60)
            .floor()
            .min(w - split - if narrow { 238. } else { 277. });
        let tw = (left + gap) / cols as f32 - gap;
        let fit = (h - top - 88. + gap) / (PER_VIEW / cols) as f32 - gap;
        let th = (tw * 0.88).min(fit.floor()).clamp(77., 175.);
        let start = s.start(rows.len());
        let visible = &rows[start..(start + PER_VIEW).min(rows.len())];
        let current = s.current(visible).expect("non-empty inventory page");
        for (i, item) in visible.iter().enumerate() {
            let tx = (tw + gap) * (i % cols) as f32;
            let ty = top + (th + gap) * (i / cols) as f32;
            let selected = item.asset == current.asset;
            let mut cell = rect(tx, ty, tw, th)
                .rounded(px(12.))
                .overflow_hidden()
                .child(self.item_art(item, tw, th));
            if item.amount > 1 {
                cell = cell.child(
                    rect(tw - 48., th - 30., 40., 23.)
                        .rounded(px(7.))
                        .bg(rgba(0x000000a6))
                        .child(
                            label(0., 11., 40., format!("×{}", item.amount), 12., MED, WHITE)
                                .text_align(TextAlign::Center),
                        ),
                );
            }
            cell = cell.child(
                rect(0., 0., tw, th)
                    .rounded(px(12.))
                    .border_2()
                    .border_color(rgba(if selected { 0xffffffdd } else { 0xffffff08 })),
            );
            d = d.child(
                click(
                    format!("inventory-{}", item.asset),
                    cell,
                    act(Action::Select(item.asset)),
                    cx,
                )
                .hover(|s| s.opacity(0.85)),
            );
        }
        let grid = (th + gap) * (PER_VIEW / cols) as f32 - gap;
        let bottom = top + grid + 16.;
        let info = if s.busy {
            "Загрузка…".to_string()
        } else {
            format!(
                "{}-{}   /   {}",
                start + 1,
                start + visible.len(),
                rows.len()
            )
        };
        d = d.child(label(
            0.,
            bottom + 19.,
            (left - 80.).max(60.),
            info,
            14.,
            MED,
            SOFT,
        ));
        let next = start + PER_VIEW < rows.len();
        if s.more() && !next && !s.busy {
            let tw = if narrow { 85. } else { 125. };
            d = d.child(btn(
                "inventory-more",
                left - 94. - tw,
                bottom,
                tw,
                38.,
                if narrow {
                    "Ещё"
                } else {
                    "Загрузить ещё"
                },
                "",
                act(Action::Fetch),
                cx,
            ));
        }
        for (i, symbol, enabled) in [(0, "left", start != 0), (1, "right", next)] {
            d = d.child(
                btn(
                    format!("inventory-page-{i}"),
                    left - 84. + i as f32 * 46.,
                    bottom,
                    38.,
                    38.,
                    "",
                    symbol,
                    act(Action::Turn(i == 1)),
                    cx,
                )
                .opacity(if enabled { 1. } else { 0.35 }),
            );
        }
        if let Some(text) = s.error {
            d = d.child(label(0., bottom + 66., left, text, 14., MED, 0xffcd91));
        }
        let (detail, dh) = self.inventory_detail(
            current,
            user,
            left + split,
            top,
            w - left - split,
            grid + 54.,
            cx,
        );
        (
            d.child(detail),
            h.max((top + dh).max(bottom + if s.error.is_some() { 86. } else { 38. }) + 40.),
        )
    }
}
