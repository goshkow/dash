use super::pages::money;
use super::*;

const W: f32 = 498.;
const INNER: f32 = W - 56.;

fn primary(y: f32, title: &str, a: A, cx: &mut Cx) -> Button {
    click(
        "accept",
        rect(28., y, INNER, 46.)
            .rounded(px(12.))
            .bg(rgb(WHITE))
            .flex()
            .items_center()
            .justify_center()
            .child(font(title.to_owned(), 16., BOLD, BG)),
        a,
        cx,
    )
    .hover(|s| s.bg(rgb(0xdddddd)))
}
fn line(y: f32, text: impl Into<SharedString>) -> Div {
    label(28., y, INNER, text, 15., REG, SOFT)
}
fn toggle(
    id: &'static str,
    y: f32,
    title: &'static str,
    on: bool,
    action: A,
    cx: &mut Cx,
) -> Button {
    let switch = rect(INNER - 55., 14., 44., 25.)
        .rounded_full()
        .bg(rgb(if on { WHITE } else { 0x484848 }))
        .child(
            rect(if on { 22. } else { 3. }, 3., 19., 19.)
                .rounded_full()
                .bg(rgb(if on { BG } else { WHITE })),
        );
    click(
        id,
        rect(28., y, INNER, 54.)
            .bg(rgb(0x303030))
            .rounded(px(10.))
            .child(label(15., 26., INNER - 86., title, 15., MED, WHITE))
            .child(switch),
        action,
        cx,
    )
    .hover(|e| e.bg(rgb(0x383838)))
}

impl Launcher {
    fn add_popup(&self, mut d: Div, cx: &mut Cx) -> Div {
        let text = self.input.trim();
        let placeholder = text.is_empty();
        let field = rect(28., 107., INNER, 51.)
            .rounded(px(11.))
            .border_1()
            .border_color(rgb(ACCENT))
            .bg(rgb(BG))
            .child(glyph(14., 25., "search", 19., MUTED))
            .child(
                label(
                    44.,
                    24.,
                    INNER - 92.,
                    if placeholder {
                        String::new()
                    } else {
                        format!("{}│", self.input)
                    },
                    16.,
                    REG,
                    if placeholder { MUTED } else { WHITE },
                )
                .when(self.select_all && !placeholder, |el| el.bg(rgb(0x555555))),
            );
        d = d
            .child(line(80., "Название игры"))
            .child(field)
            .child(click(
                "clear-title",
                rect(W - 69., 113., 36., 38.)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("x", 17., MUTED)),
                A::Clear,
                cx,
            ));
        let button = if let Some(i) = best_match(&self.games, text) {
            let g = &self.games[i];
            d = d.child(
                rect(28., 178., INNER, 125.)
                    .rounded(px(12.))
                    .bg(rgb(0x303030))
                    .child(rect(12., 10., 70., 105.).child(poster(g, 70., 105., 7.)))
                    .child(label(
                        100.,
                        29.,
                        INNER - 114.,
                        if g.owned {
                            "Уже в библиотеке"
                        } else {
                            "Найдено совпадение"
                        },
                        13.,
                        REG,
                        SOFT,
                    ))
                    .child(label(
                        100.,
                        60.,
                        INNER - 112.,
                        g.title.clone(),
                        19.,
                        BOLD,
                        WHITE,
                    ))
                    .child(label(
                        100.,
                        91.,
                        INNER - 114.,
                        if g.owned {
                            duration(g.time)
                        } else {
                            "Обложка, фон и логотип".into()
                        },
                        14.,
                        REG,
                        MUTED,
                    )),
            );
            if g.owned {
                "Открыть игру"
            } else {
                "Добавить как локальную"
            }
        } else {
            d = d.child(
                rect(28., 178., INNER, 125.)
                    .rounded(px(12.))
                    .bg(rgb(0x2d2d2d))
                    .child(glyph(21., 62., "game", 40., MUTED))
                    .child(label(
                        84.,
                        46.,
                        INNER - 94.,
                        if placeholder {
                            "Локальная игра"
                        } else {
                            text
                        }
                        .to_string(),
                        18.,
                        MED,
                        WHITE,
                    ))
                    .child(label(
                        84.,
                        78.,
                        INNER - 94.,
                        if placeholder {
                            if self.demo {
                                "Поиск по названию в демокаталоге"
                            } else {
                                "Поиск по названию в каталоге"
                            }
                        } else {
                            if self.studio.skip_art {
                                "Локальное оформление"
                            } else {
                                "Обложка при точном совпадении"
                            }
                        },
                        14.,
                        REG,
                        MUTED,
                    )),
            );
            "Добавить игру"
        };
        if !self.demo {
            let path = self.rt.picked.as_ref();
            return d
                .child(btn(
                    "pick",
                    28.,
                    314.,
                    158.,
                    37.,
                    "Выбрать .exe",
                    "plus",
                    A::Ui(Cmd::Pick),
                    cx,
                ))
                .child(label(
                    199.,
                    332.,
                    269.,
                    if !self.rt.error.is_empty() {
                        self.rt.error.clone()
                    } else {
                        path.and_then(|p| p.file_name())
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or("Файл не выбран".into())
                    },
                    14.,
                    REG,
                    SOFT,
                ))
                .child(click(
                    "art-lookup",
                    rect(28., 359., INNER, 39.)
                        .rounded(px(9.))
                        .bg(rgb(0x303030))
                        .child(glyph(
                            14.,
                            19.,
                            if self.studio.skip_art { "x" } else { "check" },
                            16.,
                            SOFT,
                        ))
                        .child(label(
                            42.,
                            19.,
                            INNER - 52.,
                            "Искать оформление в Steam по названию",
                            14.,
                            MED,
                            SOFT,
                        )),
                    A::Ui(Cmd::ToggleArt),
                    cx,
                ))
                .child(primary(
                    416.,
                    if path.is_some() {
                        "Добавить в библиотеку"
                    } else {
                        "Выбрать файл игры"
                    },
                    A::Add,
                    cx,
                ));
        }
        d.child(line(331., "Макет не читает файлы и не запускает игры."))
            .child(primary(362., button, A::Add, cx).when(placeholder, |e| e.opacity(0.45)))
    }

    pub fn popup_view(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let (title, height) = match self.popup {
            D::Choose(_, install) => (
                if install {
                    "Откуда установить?"
                } else {
                    "Открыть версию игры"
                },
                267.,
            ),

            D::Settings => ("Настройки", 467.),
            D::Account => return self.account_menu(w, h, cx),
            D::Context(i) => return self.context_menu(i, w, h, cx),
            D::Filters => ("Фильтры библиотеки", 409.),
            D::Hidden => ("Скрытые игры", (h - 64.).min(520.)),
            D::Remove(_) => ("Удаление игры", 264.),
            D::Profile if !self.demo => ("Мой профиль", 446.),
            D::Profile => ("Мой профиль", 411.),
            D::Add => ("Добавить игру", if self.demo { 436. } else { 492. }),
            D::Friend(i) => {
                let person = &self.rt.contacts[i];
                let profile = self
                    .rt
                    .profiles
                    .get(&person.linked_steam.unwrap_or(person.id));
                let extra = match profile {
                    Some(None) => 95.,
                    Some(Some(p)) => {
                        if !p.top.is_empty() || !p.member.is_empty() {
                            135.
                        } else {
                            0.
                        }
                    }
                    None => 0.,
                };
                ("Профиль друга", 325. + extra)
            }
            D::Manage(_) => ("Управление игрой", 371.),
            D::Move(i) => (
                if self.games[i].installed() {
                    "Перенести игру"
                } else {
                    "Установить игру"
                },
                330.,
            ),
            D::Delete(_) => ("Удалить с диска?", 278.),
            D::Play(_) => ("Запуск игры", 319.),

            D::Albums(i) => return self.albums(i, w, h, cx),
            D::FolderContents(n) => return self.folder_contents(n, w, h, cx),
            D::NewShelf => return self.create_shelf(w, h, cx),
            D::Trophy(i, n) => return self.trophy_view(i, n, w, h, cx),
            D::Notice => ("Сообщение", 228.),
            D::Prices(_) => ("Выберите магазин", 341.),
            D::SteamConfirm(..) => ("Передать команду Steam?", 258.),
            D::CancelDownload => ("Отменить загрузку?", 268.),
            D::InstallDisk(i) => (
                "Куда установить игру?",
                198. + (self.destinations(i).len() as f32 * 76.).min((h - 270.).max(76.)),
            ),
            D::Sources(i) => (
                "Свойства игры",
                292. + (self.games[i].sources.len() as f32 * 52.).min((h - 360.).clamp(52., 312.)),
            ),
            D::None => return div(),
        };
        let scrim = click(
            "scrim",
            rect(0., 0., w, h).bg(rgba(0x000000a6)).occlude(),
            A::Dismiss,
            cx,
        )
        .cursor_default();
        let mut d = panel((w - W) / 2., (h - height) / 2., W, height, 21.)
            .occlude()
            .bg(rgb(0x242424))
            .border_color(rgb(0x414141))
            .child(label(28., 39., INNER - 40., title, 24., BOLD, WHITE))
            .child(round("cancel", W - 60., 20., 34., "x", A::Dismiss, cx));
        d = match self.popup {
            D::SteamConfirm(id, request) => {
                let title = self
                    .rt
                    .transfers
                    .iter()
                    .find(|t| t.target == Target::Steam(id))
                    .map(|t| t.title.clone())
                    .or_else(|| {
                        self.games
                            .iter()
                            .find(|g| g.steam == id)
                            .map(|g| g.title.clone())
                    })
                    .unwrap_or_else(|| format!("Steam #{id}"));
                let action = match request {
                    SteamRequest::Update => "Обновить",
                    SteamRequest::Play => "Обновить и играть",
                    SteamRequest::Install(_) => "Установить",
                };
                d.child(line(85., format!("{action} · {title}")))
                    .child(line(119., "Steam может показать своё окно."))
                    .child(line(144., "Выбор можно изменить в настройках DASH."))
                    .child(btn(
                        "steam-once",
                        28.,
                        183.,
                        INNER * 0.43,
                        46.,
                        "Один раз",
                        "",
                        A::Ui(Cmd::ConfirmSteam(false)),
                        cx,
                    ))
                    .child(btn(
                        "steam-remember",
                        28. + INNER * 0.46,
                        183.,
                        INNER * 0.54,
                        46.,
                        "Разрешить всегда",
                        "check",
                        A::Ui(Cmd::ConfirmSteam(true)),
                        cx,
                    ))
            }
            D::CancelDownload => {
                let title = self
                    .rt
                    .cancel_download
                    .as_ref()
                    .map(|(_, title)| title.clone())
                    .unwrap_or_default();
                d.child(line(86., title))
                    .child(line(121., "Клиент может запросить подтверждение."))
                    .child(btn(
                        "keep-download",
                        28.,
                        183.,
                        INNER * 0.48,
                        49.,
                        "Оставить",
                        "",
                        A::Dismiss,
                        cx,
                    ))
                    .child(btn(
                        "confirm-cancel",
                        28. + INNER * 0.52,
                        183.,
                        INNER * 0.48,
                        49.,
                        "Отменить загрузку",
                        "x",
                        A::Ui(Cmd::ConfirmCancel),
                        cx,
                    ))
            }
            D::InstallDisk(i) => {
                let mut list = div()
                    .id("steam-folders")
                    .absolute()
                    .top(px(110.))
                    .left(px(28.))
                    .w(px(INNER))
                    .h(px(height - 198.))
                    .overflow_y_scroll();
                for (&disk, (path, free)) in &self.destinations(i) {
                    let row = div()
                        .relative()
                        .w(px(INNER))
                        .h(px(68.))
                        .mb(px(8.))
                        .rounded(px(11.))
                        .bg(rgb(0x333333))
                        .child(glyph(16., 34., "disk", 22., SOFT))
                        .child(label(
                            52.,
                            22.,
                            130.,
                            format!("Диск {disk}"),
                            16.,
                            BOLD,
                            WHITE,
                        ))
                        .child(label(
                            52.,
                            46.,
                            INNER - 93.,
                            path.to_string_lossy().to_string(),
                            13.,
                            REG,
                            MUTED,
                        ))
                        .child(
                            label(
                                163.,
                                22.,
                                INNER - 208.,
                                format!("Свободно {:.1} ГБ", *free as f64 / 1073741824.),
                                14.,
                                MED,
                                SOFT,
                            )
                            .text_align(TextAlign::Right),
                        )
                        .child(glyph(INNER - 30., 34., "right", 16., SOFT));
                    list = list.child(
                        click(
                            format!("steam-drive-{disk}"),
                            row,
                            A::Ui(Cmd::InstallDisk(i, disk)),
                            cx,
                        )
                        .hover(|s| s.bg(rgb(0x414141))),
                    );
                }
                d.child(line(82., self.games[i].title.clone()))
                    .child(list)
                    .child(line(
                        height - 59.,
                        if self.games[i].store == Store::Steam {
                            "Папки библиотек Steam"
                        } else {
                            "Диски с играми · Epic Games"
                        },
                    ))
                    .child(line(
                        height - 34.,
                        "Проверьте диск и подтвердите установку в клиенте.",
                    ))
            }
            D::Choose(i, install) => {
                let game = &self.games[i];
                d = d.child(line(85., game.title.clone()));
                for (j, store) in [Store::Steam, Store::Epic].into_iter().enumerate() {
                    if let Some(n) = game.sources.iter().position(|s| s.target.store() == store) {
                        d = d.child(btn(
                            format!("choose-{j}"),
                            28.,
                            119. + j as f32 * 58.,
                            INNER,
                            48.,
                            store.label(),
                            store.icon(),
                            A::Ui(Cmd::SelectSource(i, n, install)),
                            cx,
                        ));
                    }
                }
                d
            }
            D::Prices(i) => {
                let g = &self.games[i];
                let (steam_id, epic) = self.stores(i);
                let prices = self.product_prices(i);
                let (best, _) = self.rt.rates.compare(&prices);
                let best = best.map(|j| prices[j].0);
                let value = prices
                    .iter()
                    .find(|p| p.0 == "Steam")
                    .map(|p| p.1.clone())
                    .unwrap_or("Уточнить цену".into());
                d = d.child(line(86., g.title.clone()));
                let offer = |y: f32, store: Store, cost: String| {
                    let hot = best == Some(store.label());
                    let fg = if hot { BG } else { WHITE };
                    rect(28., y, INNER, 65.)
                        .rounded(px(11.))
                        .bg(rgb(if hot { WHITE } else { 0x323232 }))
                        .child(glyph(16., 32., store.icon(), 21., fg))
                        .child(label(50., 32., 118., store.label(), 16., MED, fg))
                        .child(
                            label(168., 32., INNER - 213., cost, 15., MED, fg)
                                .text_align(TextAlign::Right),
                        )
                        .child(glyph(INNER - 28., 32., "right", 16., fg))
                };
                if steam_id > 0 {
                    d = d.child(
                        click(
                            "check-steam",
                            offer(122., Store::Steam, value),
                            A::Ui(Cmd::Link(steam_id, Link::Store)),
                            cx,
                        )
                        .hover(|s| s.opacity(0.86)),
                    );
                } else {
                    d = d.child(line(
                        153.,
                        if self.rt.matches.get(&g.uid).is_some_and(Option::is_none) {
                            "Проверяем Steam…"
                        } else {
                            "Нет точного совпадения в Steam"
                        },
                    ));
                }
                let free = self
                    .rt
                    .shop
                    .as_ref()
                    .filter(|s| s.region == self.region)
                    .and_then(|s| {
                        s.epic
                            .iter()
                            .position(|o| o.ends > library::now() && g.matches_name(&o.title))
                    });
                d.child(
                    click(
                        "check-epic",
                        offer(
                            198.,
                            Store::Epic,
                            if free.is_some() {
                                "Бесплатно".into()
                            } else {
                                self.epic_price(&g.title)
                                    .unwrap_or(if epic {
                                        "Уточнить цену"
                                    } else {
                                        "Проверить в Epic Games"
                                    })
                                    .to_owned()
                            },
                        ),
                        A::Ui(Cmd::External(
                            free.map(Route::Free).unwrap_or(Route::Epic(i)),
                        )),
                        cx,
                    )
                    .hover(|s| s.opacity(0.86)),
                )
                .child(line(296., "Итоговую цену и регион определяет магазин."))
            }
            D::Notice => d
                .child(
                    rect(28., 80., INNER, 64.)
                        .text_size(px(16.))
                        .child(display_text(self.rt.status.clone())),
                )
                .child(primary(155., "Закрыть", A::Dismiss, cx)),
            D::Sources(i) => {
                let g = &self.games[i];
                d = d
                    .child(line(83., g.title.clone()))
                    .child(line(111., "Выберите источник для запуска"));
                let mut sources = div()
                    .id("launch-sources")
                    .absolute()
                    .top(px(137.))
                    .left(px(28.))
                    .w(px(INNER))
                    .h(px(height - 292.))
                    .overflow_y_scroll();
                for (n, source) in g.sources.iter().enumerate() {
                    let name = match &source.target {
                        Target::Steam(_) => "Steam".into(),
                        Target::Epic(_) => "Epic Games".into(),
                        Target::File(file) => file
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string(),
                    };
                    let detail = if source.dir.as_os_str().is_empty() {
                        "Не установлена".into()
                    } else {
                        source.dir.display().to_string()
                    };
                    sources = sources.child(
                        click(
                            format!("src{n}"),
                            div()
                                .relative()
                                .w(px(INNER))
                                .h(px(47.))
                                .mb(px(5.))
                                .rounded(px(9.))
                                .bg(rgb(PANEL))
                                .border_1()
                                .border_color(rgb(0x303030))
                                .child(glyph(
                                    14.,
                                    23.,
                                    if n == 0 { "check" } else { "play" },
                                    17.,
                                    WHITE,
                                ))
                                .child(label(48., 23., 121., name, 15., MED, WHITE))
                                .child(label(174., 23., INNER - 189., detail, 13., REG, SOFT)),
                            A::Ui(Cmd::Primary(i, n)),
                            cx,
                        )
                        .hover(|e| e.bg(rgb(HOVER))),
                    );
                }
                d = d.child(sources);
                if g.store == Store::Local {
                    d.child(line(height - 115., "Файлы игры останутся на компьютере."))
                        .child(primary(
                            height - 79.,
                            "Убрать ярлык из библиотеки",
                            A::Ui(Cmd::Forget(i)),
                            cx,
                        ))
                } else {
                    d.child(line(
                        height - 115.,
                        "Для переноса или удаления откройте клиент игры.",
                    ))
                    .child(primary(
                        height - 79.,
                        if g.store == Store::Steam {
                            "Хранилище Steam"
                        } else {
                            "Библиотека Epic Games"
                        },
                        A::Ui(Cmd::External(Route::Storage(i))),
                        cx,
                    ))
                }
            }
            D::Profile if !self.demo => {
                d = d.child(line(80., self.name()));
                for (n, store) in [Store::Steam, Store::Epic].into_iter().enumerate() {
                    let count = self
                        .games
                        .iter()
                        .filter(|g| self.visible(g) && g.available(Some(store), false))
                        .count();
                    let installed = self
                        .games
                        .iter()
                        .filter(|g| self.visible(g) && g.available(Some(store), true))
                        .count();
                    let live = if store == Store::Steam {
                        self.rt.live
                    } else {
                        self.rt.epic_live
                    };
                    let description = if self.rt.loading {
                        "Сканирование…".into()
                    } else if count > 0 {
                        format!("{} · установлено {installed}", model::count(count))
                    } else {
                        "Игры не найдены".into()
                    };
                    let row = rect(28., 107. + n as f32 * 82., INNER, 73.)
                        .rounded(px(12.))
                        .bg(rgb(0x303030))
                        .child(glyph(16., 36., store.icon(), 28., WHITE))
                        .child(label(57., 24., 180., store.label(), 17., MED, WHITE))
                        .child(label(57., 49., 215., description, 13.5, REG, SOFT))
                        .child(
                            label(
                                245.,
                                24.,
                                180.,
                                self.rt.social_status(store),
                                13.,
                                MED,
                                if live { GREEN } else { MUTED },
                            )
                            .text_align(TextAlign::Right),
                        );
                    d = d.child(row);
                }
                let connect = self.rt.epic_enabled && !self.rt.epic_live;
                d.child(btn(
                    "steam-friends",
                    28.,
                    279.,
                    213.,
                    40.,
                    "Друзья Steam",
                    "people",
                    A::Ui(Cmd::External(Route::Friends)),
                    cx,
                ))
                .child(btn(
                    "epic-games",
                    251.,
                    279.,
                    219.,
                    40.,
                    if self.rt.epic_busy {
                        "Подключаемся…"
                    } else if connect {
                        "Войти через Epic"
                    } else {
                        "Библиотека Epic"
                    },
                    "epic",
                    A::Ui(if connect {
                        Cmd::ConnectEpic
                    } else {
                        Cmd::External(Route::Games)
                    }),
                    cx,
                ))
                .child(btn(
                    "key",
                    28.,
                    327.,
                    INNER,
                    38.,
                    "Ключ Steam Web API",
                    "steam",
                    A::Ui(Cmd::External(Route::Key)),
                    cx,
                ))
                .child(primary(
                    378.,
                    "Обновить библиотеку  ·  F5",
                    A::Ui(Cmd::Sync),
                    cx,
                ))
            }
            D::Settings => d
                .child(line(80., "Оформление и прокрутка"))
                .child(toggle(
                    "tint",
                    104.,
                    "Подсветка в цвет игры",
                    self.tint,
                    A::ToggleTint,
                    cx,
                ))
                .child(toggle(
                    "motion",
                    168.,
                    "Анимации и плавная прокрутка",
                    self.motion,
                    A::ToggleMotion,
                    cx,
                ))
                .child(btn(
                    "initial",
                    28.,
                    237.,
                    INNER,
                    46.,
                    &format!(
                        "При запуске  ·  {}",
                        LANDING
                            .get(self.rt.prefs.start_page)
                            .unwrap_or(&LANDING[0])
                            .1
                    ),
                    "home",
                    A::Ui(Cmd::StartPage),
                    cx,
                ))
                .child(btn(
                    "hidden",
                    28.,
                    293.,
                    INNER,
                    46.,
                    "Скрытые игры",
                    "eye-off",
                    A::Show(D::Hidden),
                    cx,
                ))
                .child(line(
                    365.,
                    concat!(
                        "DASH  ",
                        env!("CARGO_PKG_VERSION"),
                        "     ·     F5   Обновить библиотеку"
                    ),
                ))
                .child(primary(394., "Готово", A::Dismiss, cx)),
            D::Filters => d
                .child(line(82., "Платформа"))
                .child(self.filters(28., 102., true, cx))
                .child(toggle(
                    "inst",
                    157.,
                    "Только установленные",
                    self.installed,
                    A::Installed,
                    cx,
                ))
                .child(toggle(
                    "fav",
                    220.,
                    "Только избранные",
                    self.studio.only_favorites,
                    A::Ui(Cmd::FavFilter),
                    cx,
                ))
                .child(btn(
                    "reset",
                    28.,
                    286.,
                    INNER,
                    37.,
                    "Сбросить фильтры",
                    "x",
                    A::Ui(Cmd::ResetFilters),
                    cx,
                ))
                .child(primary(
                    339.,
                    &format!("Показать игры  ·  {}", self.results().len()),
                    A::Dismiss,
                    cx,
                )),
            D::Hidden => {
                let mut rows = div()
                    .absolute()
                    .left(px(28.))
                    .top(px(120.))
                    .w(px(INNER))
                    .h(px(height - 147.))
                    .id("restore-list")
                    .overflow_y_scroll();
                let mut count = 0;
                for (i, g) in self
                    .games
                    .iter()
                    .enumerate()
                    .filter(|(_, g)| g.owned && self.hidden(g))
                {
                    count += 1;
                    let steam = self.rt.hidden_steam.contains(&g.steam);
                    let row = div()
                        .relative()
                        .w(px(INNER - 6.))
                        .h(px(46.))
                        .mb(px(5.))
                        .rounded(px(10.))
                        .bg(rgb(PANEL))
                        .child(label(
                            12.,
                            23.,
                            INNER - 134.,
                            g.title.clone(),
                            14.,
                            MED,
                            WHITE,
                        ))
                        .child(btn(
                            format!("restore{i}"),
                            INNER - 123.,
                            5.,
                            109.,
                            36.,
                            if steam { "В Steam" } else { "Вернуть" },
                            if steam { "steam" } else { "plus" },
                            A::Ui(Cmd::Game(
                                i,
                                if steam {
                                    GameAction::Client
                                } else {
                                    GameAction::Restore
                                },
                            )),
                            cx,
                        ));
                    rows = rows.child(row);
                }
                d.child(line(
                    84.,
                    if count == 0 {
                        "Нет скрытых игр"
                    } else {
                        "Скрытые в Steam игры можно вернуть через клиент."
                    },
                ))
                .child(rows)
            }
            D::Remove(i) => {
                let g = &self.games[i];
                let (help, button) = match g.store {
                    Store::Local => ("Файлы игры останутся на компьютере.", "Убрать ярлык"),
                    Store::Epic => (
                        "В Epic откройте меню игры и выберите «Удалить».",
                        "Открыть библиотеку Epic",
                    ),
                    Store::Steam => (
                        "Подтвердите удаление игры в клиенте Steam.",
                        "Продолжить в Steam",
                    ),
                };
                d.child(line(91., g.title.clone()))
                    .child(line(136., help))
                    .child(primary(
                        190.,
                        button,
                        A::Ui(Cmd::Game(i, GameAction::Remove)),
                        cx,
                    ))
            }
            D::Profile => {
                d = d
                    .child(
                        img("cat.svg")
                            .size(px(55.))
                            .rounded_full()
                            .absolute()
                            .left(px(28.))
                            .top(px(78.)),
                    )
                    .child(label(100., 91., 250., self.name(), 21., BOLD, WHITE))
                    .child(label(100., 121., 250., "В сети", 14., REG, SOFT))
                    .child(line(161., "Демоаккаунты"));
                for (n, (s, bal)) in [(Store::Steam, 1535), (Store::Epic, 860)]
                    .into_iter()
                    .enumerate()
                {
                    let y = 183. + n as f32 * 54.;
                    d = d.child(
                        rect(28., y, INNER, 47.)
                            .rounded(px(11.))
                            .bg(rgb(0x2e2e2e))
                            .child(glyph(15., 23., s.icon(), 20., WHITE))
                            .child(label(47., 23., 180., s.label(), 15., MED, WHITE))
                            .child(
                                label(205., 23., INNER - 220., money(bal), 16., MED, SOFT)
                                    .text_align(TextAlign::Right),
                            ),
                    );
                }
                d.child(line(
                    313.,
                    "Балансы условные. Вход в аккаунт не выполняется.",
                ))
                .child(primary(340., "Открыть магазин", A::Go(P::Shop), cx))
            }
            D::Add => self.add_popup(d, cx),
            D::Friend(i) => {
                let f = &self.rt.contacts[i];
                d = d
                    .child(rect(28., 74., 62., 62.).child(self.avatar(i, 62., true)))
                    .child(label(110., 91., 260., f.name.clone(), 21., BOLD, WHITE))
                    .child(glyph(110., 122., f.store.icon(), 17., SOFT))
                    .child(label(136., 122., 240., f.store.label(), 15., REG, SOFT));
                let (status, color) = self.contact_status(i);
                d = d.child(label(28., 175., INNER, status, 16., MED, color));
                let steam = f.store == Store::Steam || f.linked_steam.is_some();
                let key = f.linked_steam.unwrap_or(f.id);
                if let Some(info) = self.rt.profiles.get(&key) {
                    if let Some(data) = info {
                        if !data.member.is_empty() {
                            d = d.child(line(244., format!("В Steam с {}", data.member)));
                        }
                        let mut x = 28.;
                        for (id, name) in data.top.iter().filter(|(id, _)| {
                            !self.rt.hidden_steam.contains(id)
                                && !self.games.iter().any(|g| g.steam == *id && self.hidden(g))
                        }) {
                            d = d.child(
                                btn(
                                    format!("friend-top-{id}"),
                                    x,
                                    275.,
                                    140.,
                                    60.,
                                    "",
                                    "",
                                    A::Ui(Cmd::External(Route::Steam(*id))),
                                    cx,
                                )
                                .child(
                                    font(name.clone(), 14., MED, WHITE)
                                        .truncate()
                                        .max_w(px(121.)),
                                ),
                            );
                            x += 150.;
                        }
                    } else {
                        d = d.child(self.loading_rows(28., 232., INNER, 1));
                    }
                }
                if let Some(id) = self.contact_game(i) {
                    let g = &self.games[id];
                    let subtitle = if g.owned {
                        format!("В вашей библиотеке · {}", g.store.label())
                    } else {
                        "Нет в вашей библиотеке".to_string()
                    };
                    d = d.child(line(207., subtitle));
                    if !self.demo && steam {
                        d.child(btn(
                            "friend-game",
                            28.,
                            height - 76.,
                            212.,
                            45.,
                            "Страница игры",
                            "game",
                            A::Go(P::Game(id)),
                            cx,
                        ))
                        .child(btn(
                            "friend-steam",
                            251.,
                            height - 76.,
                            219.,
                            45.,
                            "Профиль Steam",
                            "steam",
                            A::Ui(Cmd::External(Route::Community(i))),
                            cx,
                        ))
                    } else {
                        d.child(primary(
                            height - 76.,
                            "Открыть страницу игры",
                            A::Go(P::Game(id)),
                            cx,
                        ))
                    }
                } else if self.demo || !steam {
                    d.child(primary(height - 76., "Закрыть", A::Dismiss, cx))
                } else {
                    d.child(primary(
                        height - 76.,
                        "Открыть профиль Steam",
                        A::Ui(Cmd::External(Route::Community(i))),
                        cx,
                    ))
                }
            }
            D::Manage(i) => {
                let g = &self.games[i];
                d = d.child(line(83., g.title.clone()));
                for (n, (text, ic, a)) in [
                    ("Страница игры", "info", A::Go(P::Game(i))),
                    (
                        if g.favorite {
                            "Убрать из избранного"
                        } else {
                            "В избранное"
                        },
                        "heart",
                        A::Favorite(i),
                    ),
                    (
                        if g.installed() {
                            "Перенести игру"
                        } else {
                            "Установить игру"
                        },
                        "disk",
                        A::Show(D::Move(i)),
                    ),
                    ("Удалить с диска", "bin", A::Show(D::Delete(i))),
                ]
                .into_iter()
                .enumerate()
                {
                    if n != 3 || g.installed() {
                        d = d.child(btn(
                            format!("item{n}"),
                            28.,
                            112. + n as f32 * 60.,
                            INNER,
                            50.,
                            text,
                            ic,
                            a,
                            cx,
                        ));
                    }
                }
                d
            }
            D::Move(i) => {
                let g = &self.games[i];
                d = d
                    .child(line(85., format!("{}   ·   {} ГБ", g.title, g.gb)))
                    .child(line(119., "Выберите диск в демонстрационной библиотеке."));
                for (n, drive) in ['C', 'D'].into_iter().enumerate() {
                    let current = g.drive == drive;
                    let free = self.disk_info(drive)[2];
                    let card = panel(28. + n as f32 * 228., 153., 214., 94., 12.)
                        .child(glyph(17., 29., "disk", 20., SOFT))
                        .child(label(
                            49.,
                            29.,
                            135.,
                            format!("Диск {drive}:"),
                            17.,
                            MED,
                            WHITE,
                        ))
                        .child(label(
                            17.,
                            63.,
                            183.,
                            if current {
                                "Уже здесь".into()
                            } else {
                                if free < g.gb {
                                    "Мало места".into()
                                } else {
                                    format!("Свободно {free} ГБ")
                                }
                            },
                            14.,
                            REG,
                            SOFT,
                        ));
                    if current || free < g.gb {
                        d = d.child(card.opacity(0.52))
                    } else {
                        d = d.child(
                            click(format!("to{n}"), card, A::Move(i, drive), cx)
                                .hover(|e| e.border_color(rgb(BRIGHT))),
                        );
                    }
                }
                d.child(line(283., "Файлы на компьютере останутся на месте."))
            }
            D::Delete(i) => d
                .child(line(85., self.games[i].title.clone()))
                .child(line(124., "Изменится только статус в макете."))
                .child(line(152., "Игра и сохранения останутся на компьютере."))
                .child(primary(
                    201.,
                    "Снять отметку об установке",
                    A::Delete(i),
                    cx,
                )),
            D::Play(i) => {
                let g = &self.games[i];
                d.child(rect(28., 81., 80., 120.).child(poster(g, 80., 120., 9.)))
                    .child(label(128., 104., 336., g.title.clone(), 18., BOLD, WHITE))
                    .child(label(128., 138., 336., g.store.label(), 14., REG, SOFT))
                    .child(label(
                        128.,
                        171.,
                        336.,
                        "Деморежим. Игра не запущена.",
                        15.,
                        REG,
                        SOFT,
                    ))
                    .child(primary(240., "На страницу игры", A::Go(P::Game(i)), cx))
            }
            _ => d,
        };
        rect(0., 0., w, h).child(scrim).child(d)
    }
}
