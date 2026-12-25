use super::*;

impl Launcher {
    pub(super) fn friends(&self, mut d: Div, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let visible = |i: usize| {
            self.friends_filter
                .is_none_or(|s| s == self.rt.contacts[i].store)
        };
        let count = (0..self.rt.contacts.len())
            .filter(|&i| visible(i) && self.rt.contacts[i].playing())
            .count();
        d = d.child(self.filters(w - 274., 41., false, cx)).child(label(
            0.,
            126.,
            w,
            format!("Сейчас играют  ·  {count}"),
            22.,
            BOLD,
            WHITE,
        ));
        let cols = if w >= 1030. { 2 } else { 1 };
        let cw = (w + 20.) / cols as f32 - 20.;
        let mut slot = 0;
        if !self.demo {
            let epic = self.friends_filter == Some(Store::Epic);
            d = d
                .child(label(
                    0.,
                    162.,
                    w - 230.,
                    if self.friends_filter.is_none() {
                        format!(
                            "Steam · {}      Epic Games · {}",
                            self.rt.social_status(Store::Steam),
                            self.rt.social_status(Store::Epic)
                        )
                    } else if epic && self.rt.epic_live {
                        "Здесь видны друзья, разрешившие показывать свой статус в Epic.".into()
                    } else if epic && self.rt.epic_busy {
                        "Проверяем доступ к друзьям Epic Games…".into()
                    } else if epic {
                        self.rt
                            .epic_error
                            .unwrap_or(
                                "Друзья Epic недоступны в этой сборке. Установленные игры видны в библиотеке.",
                            )
                            .into()
                    } else if self.rt.live || self.rt.steam_enabled || self.rt.steam_busy {
                        self.rt.social_status(Store::Steam).into()
                    } else {
                        "Доступны сохранённые контакты. Видимость статуса зависит от профиля Steam."
                            .into()
                    },
                    15.,
                    REG,
                    MUTED,
                ))
                .child(btn(
                    "open-friends",
                    w - 214.,
                    139.,
                    214.,
                    41.,
                    if epic {
                        if self.rt.epic_live || !epic_social::ready() {
                            "Библиотека Epic"
                        } else if self.rt.epic_busy {
                            "Ожидание входа…"
                        } else {
                            "Войти через Epic"
                        }
                    } else {
                        "Друзья Steam"
                    },
                    if epic { "epic" } else { "steam" },
                    A::Ui(if epic && !self.rt.epic_live && epic_social::ready() {
                        Cmd::ConnectEpic
                    } else {
                        Cmd::External(if epic { Route::Games } else { Route::Friends })
                    }),
                    cx,
                ));
        }
        let start = if self.demo { 163. } else { 210. };
        let mut sessions = std::collections::BTreeMap::<usize, Vec<usize>>::new();
        let mut remaining = [vec![], vec![], vec![]];
        for (id, person) in self
            .rt
            .contacts
            .iter()
            .enumerate()
            .filter(|(i, _)| visible(*i))
        {
            if person.playing() {
                if let Some(game) = self.contact_game(id) {
                    sessions.entry(game).or_default().push(id);
                    continue;
                }
            }
            let group = if person.availability.online() {
                0
            } else if matches!(
                person.availability,
                Availability::Unknown | Availability::Private
            ) {
                2
            } else {
                1
            };
            remaining[group].push(id);
        }
        if sessions.is_empty() && remaining.iter().all(Vec::is_empty) {
            d = d.child(
                panel(0., start + 8., w, 106., 14.)
                    .child(glyph(24., 53., "people", 28., MUTED))
                    .child(label(
                        70.,
                        38.,
                        w - 90.,
                        "Пока нет доступных контактов",
                        18.,
                        MED,
                        WHITE,
                    ))
                    .child(label(
                        70.,
                        69.,
                        w - 90.,
                        "Проверьте подключения и настройки приватности профиля.",
                        15.,
                        REG,
                        MUTED,
                    )),
            );
        }
        for (i, ids) in sessions {
            let g = &self.games[i];
            for ids in ids.chunks(2) {
                let x = (slot % cols) as f32 * (cw + 20.);
                let y = start + (slot / cols) as f32 * 206.;
                slot += 1;
                if y + 205. < self.scroll || y > self.scroll + h + 32. {
                    continue;
                }
                let left = (cw * 0.42).min(352.);
                let banner = rect(0., 0., left, 185.)
                    .rounded(px(17.))
                    .overflow_hidden()
                    .child(picture(g.key, Small, left, 185., 17.))
                    .child(
                        fade(left + 4., 189., 0., 0x080808f5, 0x08080800, 0.64)
                            .left(px(-2.))
                            .top(px(-2.)),
                    )
                    .when(
                        !thumbnail_has_title(g) && !self.moving_source(i, x, y),
                        |el| el.child(logo(g, 18., 104., left - 40., 53.)),
                    );
                let mut item = rect(x, y, cw, 185.)
                    .rounded(px(17.))
                    .bg(rgb(PANEL))
                    .child(
                        click(
                            format!("session{i}-{slot}"),
                            rounded_edges(banner, left, 185., 17.),
                            A::Ui(Cmd::Open(i, [x, y - self.scroll, left, 185.])),
                            cx,
                        )
                        .hover(|s| s.opacity(0.82)),
                    )
                    .child(click(
                        format!("session-title{i}-{slot}"),
                        rect(left + 15., 7., cw - left - 25., 43.)
                            .child(label(
                                5.,
                                21.,
                                cw - left - 68.,
                                g.title.clone(),
                                17.,
                                BOLD,
                                WHITE,
                            ))
                            .child(glyph(cw - left - 52., 21., "arrow", 18., MUTED)),
                        A::Ui(Cmd::Open(i, [x, y - self.scroll, left, 185.])),
                        cx,
                    ));
                for (n, &j) in ids.iter().enumerate() {
                    let f = &self.rt.contacts[j];
                    let width = cw - left - 20.;
                    let player = rect(left + 10., 54. + n as f32 * 60., width, 55.)
                        .rounded(px(10.))
                        .child(rect(10., 7., 41., 41.).child(self.avatar(j, 41., true)))
                        .child(label(
                            65.,
                            15.,
                            width - 112.,
                            f.name.clone(),
                            16.,
                            MED,
                            WHITE,
                        ))
                        .child(label(
                            65.,
                            39.,
                            width - 84.,
                            if f.minutes > 0 {
                                format!("{}  ·  {} мин", f.store.label(), f.minutes)
                            } else {
                                format!(
                                    "{} · {}",
                                    f.store.label(),
                                    if !f.detail.is_empty() {
                                        &f.detail
                                    } else {
                                        f.availability.label()
                                    }
                                )
                            },
                            13.,
                            REG,
                            MUTED,
                        ))
                        .child(glyph(width - 32., 18., f.store.icon(), 17., SOFT));
                    item = item.child(
                        click(format!("playing{j}"), player, A::Show(D::Friend(j)), cx)
                            .hover(|s| s.bg(rgb(HOVER))),
                    );
                }
                d = d.child(item);
            }
        }
        let mut y = start + ((slot + cols - 1) / cols) as f32 * 206. + 28.;
        for (mut ids, heading) in
            remaining
                .into_iter()
                .zip(["В сети", "Не в сети", "Без доступного статуса"])
        {
            if ids.is_empty() {
                continue;
            }
            ids.sort_by_cached_key(|&id| {
                let f = &self.rt.contacts[id];
                (!f.playing(), f.name.to_lowercase())
            });
            d = d.child(label(
                0.,
                y,
                w,
                format!("{heading}  ·  {}", ids.len()),
                21.,
                BOLD,
                WHITE,
            ));
            y += 34.;
            for j in ids {
                if y + 90. >= self.scroll && y < self.scroll + h + 32. {
                    d = d.child(self.person(j, y, w, cx));
                }
                y += 88.;
            }
            y += 28.;
        }
        (d, y + 32.)
    }
}
