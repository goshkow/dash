use super::*;
impl Launcher {
    pub fn top_navigation(&self, w: f32, cx: &mut Cx) -> Div {
        let compact = w < 1110.;
        let left = if compact { 99. } else { 146. };
        let mut d = rect(0., 0., w, TOP_NAV)
            .occlude()
            .bg(hsla(0.71875, 0., 0.084, 0.997))
            .child(rect(0., 0., w, TOP_NAV - 1.).bg(rgba(0x17171766)))
            .border_b_1()
            .border_color(rgba(0xffffff12))
            .flex()
            .items_center()
            .gap(px(3.));
        d = d.child(
            div()
                .relative()
                .flex_none()
                .w(px(left))
                .h_full()
                .flex()
                .justify_center()
                .items_center()
                .window_control_area(WindowControlArea::Drag)
                .child(
                    svg()
                        .path("dash-srez.svg")
                        .w(px(left - 30.))
                        .h(px(30.))
                        .text_color(rgb(WHITE)),
                ),
        );
        for (n, (page, name)) in LANDING.iter().copied().take(5).enumerate() {
            let t = motion::smooth(self.studio.nav[n]);
            let item = div()
                .relative()
                .flex_none()
                .h(px(38.))
                .px(px(if compact { 9. } else { 16. }))
                .rounded(px(11.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(if compact { 5. } else { 8. }))
                .bg(rgba(0xffffff00 | (t * 38.) as u32))
                .child(self.nav_symbol(n, if compact { 16. } else { 18. }))
                .child(
                    font(name, if compact { 13. } else { 14.5 }, MED, WHITE)
                        .opacity(0.82 + t * 0.18),
                );
            d = d.child(
                click(format!("upper-{n}"), item, A::Go(page), cx).hover(|s| s.bg(rgb(HOVER))),
            );
        }
        let photo = rect(6., 5., 28., 28.)
            .rounded(px(7.))
            .bg(rgb(HOVER))
            .flex()
            .items_center()
            .justify_center();
        let photo = if let Some(path) = &self.rt.avatar {
            photo.child(art::framed(img(path.clone()), 28., 28., 7.))
        } else if self.demo {
            photo.child(img("cat.svg").size(px(28.)).rounded(px(7.)))
        } else {
            photo.child(font(
                self.name().chars().take(1).collect::<String>(),
                14.,
                MED,
                WHITE,
            ))
        };

        d.child(
            div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag),
        )
        .when_some(self.rt.updater.badge(), |bar, status| {
            let item = div()
                .flex_none()
                .flex()
                .items_center()
                .h(px(36.))
                .px(px(8.))
                .gap(px(6.))
                .rounded(px(9.))
                .bg(rgba(0x74bcff20))
                .child(icon("download", 16., 0x74bcff))
                .when(w >= 1300., |item| item.child(font(status, 13., MED, WHITE)));
            bar.child(
                click("upper-update", item, A::Go(P::Downloads), cx).hover(|s| s.bg(rgb(HOVER))),
            )
        })
        .when_some(
            self.rt.transfers.iter().find(|t| {
                self.show_download(t)
                    && (self.transfer_pending(t)
                        || matches!(
                            t.phase,
                            library::downloads::Phase::Waiting
                                | library::downloads::Phase::Downloading
                                | library::downloads::Phase::Staging
                                | library::downloads::Phase::Verifying
                        ))
            }),
            |bar, t| {
                let detail = w >= 1210.;
                let mut item = div()
                    .flex_none()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(9.))
                    .h(px(36.))
                    .px(px(8.))
                    .gap(px(7.))
                    .child(icon("download", 16., 0x74bcff));
                if detail {
                    let status = t
                        .progress()
                        .filter(|_| !self.transfer_pending(t))
                        .map_or_else(
                            || {
                                if self.transfer_pending(t) {
                                    "Запрос…"
                                } else {
                                    t.phase.label()
                                }
                                .to_owned()
                            },
                            |p| format!("{:.0}%", p * 100.),
                        );
                    item = item.child(font(status, 13., MED, WHITE));
                }
                bar.child(
                    click("upper-download", item, A::Go(P::Downloads), cx)
                        .hover(|s| s.bg(rgb(HOVER))),
                )
            },
        )
        .child(
            click(
                "upper-profile",
                div()
                    .relative()
                    .flex_none()
                    .h(px(38.))
                    .pl(px(42.))
                    .pr(px(10.))
                    .rounded(px(10.))
                    .bg(rgba(0xffffff12))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(photo)
                    .child(
                        font(self.name(), 14., MED, WHITE)
                            .max_w(px(if compact { 67. } else { 152. }))
                            .truncate(),
                    )
                    .child(icon("down", 13., MUTED)),
                A::Show(D::Account),
                cx,
            )
            .hover(|s| s.bg(rgb(HOVER))),
        )
        .child(div().flex_none().w(px(WINDOW_CONTROLS + 10.)))
    }
    pub(super) fn nav_symbol(&self, n: usize, size: f32) -> Div {
        let t = motion::smooth(self.studio.nav[n]);
        div()
            .relative()
            .flex_none()
            .size(px(size))
            .child(
                glyph(
                    0.,
                    size / 2.,
                    ["home", "library", "bag", "people", "disk"][n],
                    size,
                    MUTED,
                )
                .opacity(1. - t),
            )
            .child(
                glyph(
                    0.,
                    size / 2.,
                    [
                        "filled",
                        "books-solid",
                        "bag-solid",
                        "people-solid",
                        "disk-solid",
                    ][n],
                    size,
                    WHITE,
                )
                .opacity(t),
            )
    }
    pub fn library_browser(&mut self, side: f32, h: f32, cx: &mut Cx) -> Div {
        let mut list = rect(0., TOP_NAV, side, h)
            .bg(rgb(SIDE))
            .overflow_hidden()
            .border_r_1()
            .border_color(rgba(0xffffff12));
        let allowed = self
            .results()
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
        let mut rows = Vec::new();
        for (n, s) in self.studio.shelves.iter().enumerate() {
            let mut items = s
                .items
                .iter()
                .copied()
                .filter(|i| {
                    allowed.contains(i)
                        && match s.special {
                            1 => self.games[*i].favorite,
                            3 => self.games[*i].installed(),
                            _ => true,
                        }
                })
                .collect::<Vec<_>>();
            if items.is_empty() {
                continue;
            }
            items.sort_by_cached_key(|&i| self.games[i].title.to_lowercase());
            rows.push((n, None, items.len()));
            if !self.studio.browser_folded.contains(&n) {
                rows.extend(items.into_iter().map(|i| (n, Some(i), 0)));
            }
        }
        let full = rows.len() as f32 * 36. + 14.;
        let limit = (full - h).max(0.);
        let st = &mut self.studio;
        st.browser_target = st.browser_target.clamp(0., limit);
        st.browser_scroll = st.browser_scroll.clamp(0., limit);
        let pos = st.browser_scroll;
        for (k, (n, index, count)) in rows.into_iter().enumerate() {
            let y = 7. + 36. * k as f32 - pos;
            if y < -36. || y > h {
                continue;
            }
            let Some(i) = index else {
                let closed = self.studio.browser_folded.contains(&n);
                list = list.child(
                    rect(6., y, side - 16., 34.)
                        .id(("browser-group", n))
                        .cursor_pointer()
                        .rounded(px(7.))
                        .hover(|s| s.bg(rgb(HOVER)))
                        .child(glyph(
                            6.,
                            17.,
                            if closed { "right" } else { "down" },
                            13.,
                            MUTED,
                        ))
                        .child(label(
                            24.,
                            17.,
                            side - 76.,
                            self.studio.shelves[n].name.clone(),
                            13.,
                            BOLD,
                            SOFT,
                        ))
                        .child(
                            label(side - 52., 17., 30., count.to_string(), 12., MED, MUTED)
                                .text_align(TextAlign::Right),
                        )
                        .on_click(cx.listener(move |a, _, _, cx| {
                            if !a.studio.browser_folded.insert(n) {
                                a.studio.browser_folded.remove(&n);
                            }
                            cx.notify();
                        })),
                );
                continue;
            };
            let g = &self.games[i];
            let row = self.transfer_for(g).and_then(|j| self.rt.transfers.get(j));
            let mid = if row.is_some() { 10. } else { 18. };
            let origin = [12. - side - self.studio.pad, y + 8., 20., 20.];
            let moving = self.studio.flight.is_some_and(|f| {
                f.old == P::Games
                    && f.game == i
                    && f.from[2] == 20.
                    && (f.from[1] - origin[1]).abs() < 0.5
            });
            let mut entry = rect(0., y, side - 7., 36.)
                .child(
                    rect(12., 8., 20., 20.)
                        .opacity(if moving { 0. } else { 1. })
                        .rounded(px(4.))
                        .bg(rgb(HOVER))
                        .overflow_hidden()
                        .child(
                            label(
                                0.,
                                10.,
                                20.,
                                g.title.chars().take(1).collect::<String>(),
                                12.,
                                MED,
                                SOFT,
                            )
                            .text_align(TextAlign::Center),
                        )
                        .when(g.key != "custom" || g.steam > 0, |d| {
                            d.child(
                                picture(g.key, art::Kind::AppIcon(g.steam), 20., 20., 4.)
                                    .absolute()
                                    .left_0()
                                    .top_0(),
                            )
                        }),
                )
                .child(label(
                    40.,
                    mid,
                    side - 53.,
                    g.title.clone(),
                    14.,
                    MED,
                    if row.is_some() {
                        0x79c6ff
                    } else if g.installed() {
                        WHITE
                    } else {
                        MUTED
                    },
                ));
            if let Some(row) = row {
                let status = row.progress().filter(|p| *p > 0.).map_or_else(
                    || row.phase.label().to_string(),
                    |p| format!("{} · {:.0}%", row.phase.label(), p * 100.),
                );
                entry = entry.child(label(40., 26., side - 53., status, 11., MED, 0x79c6ff));
            }
            list = list.child(
                click(
                    format!("browse-{n}-{i}"),
                    entry,
                    A::Ui(Cmd::Open(i, origin)),
                    cx,
                )
                .hover(|s| s.bg(rgb(HOVER))),
            );
        }
        if limit > 0. {
            let thumb = ((h - 16.) * h / full).max(32.);
            let travel = h - 16. - thumb;
            list = list.child(
                rect(side - 11., 8. + pos / limit * travel, 11., thumb)
                    .id("library-thumb")
                    .child(rect(3., 0., 4., thumb).rounded_full().bg(rgba(0xffffff58)))
                    .hover(|s| s.bg(rgba(0xffffff15)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |a, e: &MouseDownEvent, _, cx| {
                            a.studio.browser_grab =
                                Some((e.position.y.into(), pos, limit / travel));
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        div().child(list.id("game-browser").on_scroll(cx.listener(
            move |a, e: &ScrollEvent, _, cx| {
                a.studio.browser_target = (a.studio.browser_target
                    - f32::from(e.delta.pixel_delta(px(36.)).y))
                .clamp(0., limit);
                cx.stop_propagation();
                cx.notify();
            },
        )))
    }
    pub(super) fn account_menu(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let rows = [
            ("Мой профиль", "person", A::Go(P::Showcase)),
            ("Друзья", "people", A::Go(P::Friends)),
            ("Загрузки", "download", A::Go(P::Downloads)),
            ("Настройки", "gear", A::Show(D::Settings)),
        ];
        let mut menu = panel(w - WINDOW_CONTROLS - 224., TOP_NAV + 4., 214., 164., 14.)
            .occlude()
            .bg(rgb(0x252525))
            .border_color(rgba(0xffffff16))
            .shadow_lg();
        for (n, (title, symbol, action)) in rows.into_iter().enumerate() {
            menu = menu.child(
                click(
                    format!("account-{n}"),
                    rect(6., 6. + n as f32 * 38., 202., 38.)
                        .rounded(px(9.))
                        .child(glyph(12., 19., symbol, 17., SOFT))
                        .child(label(41., 19., 155., title, 14., MED, WHITE)),
                    action,
                    cx,
                )
                .hover(|s| s.bg(rgb(HOVER))),
            );
        }
        rect(0., 0., w, h)
            .child(
                click(
                    "dismiss-account",
                    rect(0., 0., w, h).occlude(),
                    A::Dismiss,
                    cx,
                )
                .cursor_default(),
            )
            .child(menu)
    }
    pub(super) fn settings_page(&self, mut d: Div, w: f32, cx: &mut Cx) -> (Div, f32) {
        let ready = epic_social::ready();
        let linked = self.games.iter().any(|g| g.owned && g.store == Store::Epic);
        let sections = [
            (
                "Интерфейс",
                vec![
                    (
                        "Навигация",
                        if self.rt.prefs.top_nav {
                            "Сверху"
                        } else {
                            "Слева"
                        },
                        A::TopNav,
                    ),
                    (
                        "Список игр слева при верхней навигации",
                        if self.rt.prefs.hide_browser {
                            "Скрыт"
                        } else {
                            "Виден"
                        },
                        A::ToggleBrowser,
                    ),
                    (
                        "Что нового в библиотеке",
                        if self.rt.prefs.hide_library_news {
                            "Скрыто"
                        } else {
                            "Видно"
                        },
                        A::ToggleLibraryNews,
                    ),
                    (
                        "Анимации",
                        if self.motion {
                            "Включены"
                        } else {
                            "Выключены"
                        },
                        A::ToggleMotion,
                    ),
                    (
                        "Подсветка в цвет игры",
                        if self.tint {
                            "Включена"
                        } else {
                            "Выключена"
                        },
                        A::ToggleTint,
                    ),
                    (
                        "Стартовая страница",
                        LANDING
                            .get(self.rt.prefs.start_page)
                            .unwrap_or(&LANDING[0])
                            .1,
                        A::Ui(Cmd::StartPage),
                    ),
                ],
            ),
            (
                "Библиотека и подключения",
                vec![
                    ("Скрытые игры", "Управление", A::Show(D::Hidden)),
                    ("Steam и Epic Games", "Обновить игры", A::Ui(Cmd::Sync)),
                    (
                        if self.rt.epic_live {
                            "Друзья Epic Games"
                        } else if ready {
                            "Аккаунт Epic Games"
                        } else if linked {
                            "Epic Games · игры подключены"
                        } else {
                            "Epic Games · локальные игры"
                        },
                        if self.rt.epic_live {
                            "Открыть"
                        } else if ready {
                            "Войти через Epic"
                        } else {
                            "Синхронизировать"
                        },
                        if self.rt.epic_live {
                            A::Go(P::Friends)
                        } else if ready {
                            A::Ui(Cmd::ConnectEpic)
                        } else {
                            A::Ui(Cmd::Sync)
                        },
                    ),
                    (
                        "Команды установки Steam (клиент может появиться)",
                        if self.rt.prefs.steam_commands {
                            "Включены"
                        } else {
                            "Выключены"
                        },
                        A::ToggleSteamCommands,
                    ),
                    (
                        "Загрузки и обновления",
                        "Открыть очередь",
                        A::Go(P::Downloads),
                    ),
                ],
            ),
        ];
        let mut y = 126.;
        let width = w.min(950.);
        if self.rt.updater.state != crate::update::State::Off {
            d = d.child(self.app_update_panel(y, width, cx));
            y += 82.;
        }
        for (title, rows) in sections {
            d = d.child(label(0., y, width, title, 20., MED, SOFT));
            y += 28.;
            for (name, value, act) in rows {
                d = d.child(
                    panel(0., y, width, 59., 12.)
                        .child(label(20., 29., width - 238., name, 16., MED, WHITE))
                        .child(chip(
                            format!("preference-{y}"),
                            width - 205.,
                            11.,
                            192.,
                            value,
                            false,
                            act,
                            cx,
                        )),
                );
                y += 65.;
            }
            y += 38.;
        }
        if !ready {
            d=d.child(label(0.,y-12.,width,"Друзья Epic недоступны в этой сборке. Установленные игры добавляются автоматически.",14.,REG,MUTED));
        }
        d = d.child(label(
            0.,
            y + 23.,
            width,
            "Курсы валют · ExchangeRate-API · www.exchangerate-api.com",
            13.,
            REG,
            MUTED,
        ));
        d = d
            .child(rect(0., y + 65., width, 1.).bg(rgba(0xffffff12)))
            .child(
                rect(0., y + 94., width, 29.).flex().justify_center().child(
                    svg()
                        .path("dash-srez.svg")
                        .w(px(118.))
                        .h(px(29.))
                        .text_color(rgb(WHITE)),
                ),
            )
            .child(
                label(0., y + 140., width, "by goshkow", 13., REG, MUTED)
                    .text_align(TextAlign::Center),
            );
        (d, y + 187.)
    }
}
