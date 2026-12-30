use super::*;

mod controls;

const TABS: [(&str, &str, &str); 8] = [
    (
        "person",
        "Аккаунты",
        "Игры из подключённых аккаунтов появляются в общей библиотеке.",
    ),
    (
        "gear",
        "Интерфейс",
        "Выберите положение меню и стартовую страницу.",
    ),
    (
        "library",
        "Библиотека",
        "Настройте поиск игр на диске и вид библиотеки.",
    ),
    (
        "download",
        "Загрузки",
        "Общая очередь для Steam и Epic Games.",
    ),
    (
        "bag",
        "Платежи",
        "Баланс и способы оплаты в подключённых магазинах.",
    ),
    (
        "game",
        "Big Picture",
        "Настройте звуки меню и управление геймпадом.",
    ),
    (
        "expand",
        "Оверлей",
        "Друзья, чаты, заметки, руководства и достижения прямо в игре.",
    ),
    (
        "people",
        "Сообщения",
        "Уведомления, история переписки и звонки.",
    ),
];
pub(super) const TAB_COUNT: usize = TABS.len();
const ORDER: [usize; TAB_COUNT] = [0, 1, 2, 3, 7, 5, 6, 4];

#[derive(Clone, Copy)]
struct Layout {
    compact: bool,
    nav: f32,
    x: f32,
    width: f32,
    offset: f32,
}
impl Layout {
    fn new(w: f32) -> Self {
        let compact = w < 846.;
        let nav = if compact {
            w
        } else {
            (w * 0.21).clamp(196., 280.)
        };
        let x = if compact {
            0.
        } else {
            nav + (w * 0.028).clamp(24., 52.)
        };
        Self {
            compact,
            nav,
            x,
            width: w - x,
            offset: if compact { 220. } else { 112. },
        }
    }
    fn nav_height(self) -> f32 {
        if self.compact {
            90.
        } else {
            51. * ORDER.len() as f32 - 6.
        }
    }

    fn tab(self, slot: usize, top: f32) -> [f32; 3] {
        if self.compact {
            let cell = (self.nav + 5.) / 4.;
            [
                (slot % 4) as f32 * cell,
                top + 46. * (slot / 4) as f32,
                cell - 5.,
            ]
        } else {
            [0., top + 51. * slot as f32, self.nav]
        }
    }

    fn navigation(self, mut page: Div, current: usize, scroll: f32, end: f32, cx: &mut Cx) -> Div {
        let start = if self.compact {
            102.
        } else {
            (scroll + 26.).clamp(112., (end - self.nav_height() - 12.).max(112.))
        };
        for (slot, n) in ORDER.into_iter().enumerate() {
            let (icon, name, _) = TABS[n];
            let [x, top, w] = self.tab(slot, start);
            let active = current == n;
            let col = if active { WHITE } else { SOFT };
            let mut item = rect(x, top, w, if self.compact { 40. } else { 45. })
                .rounded(px(12.))
                .when(active, |d| d.bg(rgb(0x373737)));
            if self.compact && w < 154. {
                item = item.child(
                    label(
                        1.,
                        20.,
                        w - 2.,
                        name,
                        if w < 113. { 12. } else { 14. },
                        MED,
                        col,
                    )
                    .text_align(TextAlign::Center),
                );
            } else {
                let mid = if self.compact { 20. } else { 22. };
                item = item.child(glyph(14., mid, icon, 19., col)).child(label(
                    44.,
                    mid,
                    w - 49.,
                    name,
                    if self.compact { 14. } else { 16. },
                    MED,
                    col,
                ));
                if active && !self.compact {
                    item = item.child(glyph(w - 29., mid, "right", 15., SOFT));
                }
            }
            // Clicking the already-selected tab at the top must not replay
            // the content entrance. A scrolled tab can still return to top.
            if active && scroll <= 0. {
                page = page.child(item);
                continue;
            }
            page = page.child(
                click(
                    format!("settings-page-{n}"),
                    item,
                    A::Ui(Cmd::SettingsTab(n)),
                    cx,
                )
                .hover(move |e| e.bg(rgb(if active { 0x3c3c3c } else { 0x282828 }))),
            );
        }
        page
    }
}

enum Control<'a> {
    Switch(usize),
    Value(&'a str),
    Link(&'a str),
    Shortcut(&'a str),
    Checking,
}

fn steam_module_control(installed: Option<bool>) -> Control<'static> {
    match installed {
        Some(true) => Control::Value("Установлен"),
        Some(false) => Control::Link("Установить"),
        None => Control::Checking,
    }
}

fn account_row(
    width: f32,
    store: Store,
    status: String,
    error: bool,
    button: &str,
    action: A,
    cx: &mut Cx,
) -> Div {
    let chip_w = if width < 620. { 116. } else { 136. };
    let text_w = width - chip_w - 98.;
    rect(0., 0., width, 82.)
        .child(glyph(20., 41., store.icon(), 29., WHITE))
        .child(label(66., 28., text_w, store.label(), 17., BOLD, WHITE))
        .child(label(
            66.,
            54.,
            text_w,
            status,
            14.,
            REG,
            if error { 0xffaaa5 } else { SOFT },
        ))
        .child(chip(
            if store == Store::Steam {
                "steam-link"
            } else {
                "egs-link"
            },
            width - chip_w - 16.,
            22.,
            chip_w,
            button,
            true,
            action,
            cx,
        ))
}

fn steam_status_segments(
    width: f32,
    owner: u64,
    generation: u64,
    selected: dash_cm::Status,
    cx: &mut Cx,
) -> (Div, f32) {
    use dash_cm::Status;
    let columns = if width < 500. { 2 } else { 4 };
    let height = 8. + 36. * (4 / columns) as f32;
    let stacked = width < 646.;
    let x = if stacked {
        14.
    } else {
        (width - 598.).max(176.)
    };
    let top = if stacked { 40. } else { 11. };
    let row_h = top + height + 13.;
    let row = rect(0., 80., width, row_h)
        .child(rect(19., 0., width - 38., 1.).bg(rgba(0xffffff0f)))
        .child(label(
            20.,
            if stacked { 21. } else { top + height * 0.5 },
            154.,
            "Статус для друзей",
            15.,
            MED,
            WHITE,
        ));
    let w = width - x - 14.;
    let cell = (w - 8.) / columns as f32;
    let mut group = rect(x, top, w, height).rounded(px(12.)).bg(rgb(BG));
    for (i, state) in Status::ALL.into_iter().enumerate() {
        let (name, dot) = match state {
            Status::Online => ("В сети", GREEN),
            Status::Away => ("Отошёл", 0xf1c279),
            Status::Busy => ("Занят", 0xff8989),
            Status::Invisible => ("Невидимый", 0xb5b5b5),
        };
        let active = state == selected;
        let button = rect(
            4. + cell * (i % columns) as f32,
            4. + 36. * (i / columns) as f32,
            cell,
            36.,
        )
        .rounded(px(9.))
        .when(active, |e| e.bg(rgb(0x424242)))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .when(cell >= 108., |e| {
            e.child(div().size(px(7.)).rounded_full().bg(rgb(dot)))
        })
        .child(font(
            name,
            if cell < 125. { 13. } else { 14. },
            MED,
            if active { WHITE } else { SOFT },
        ));
        let command = Cmd::SteamStatus(owner, generation, state);
        group = group.child(
            click(
                format!("steam-status-{generation}-{i}"),
                button,
                A::Ui(command),
                cx,
            )
            .hover(move |e| e.bg(rgb(if active { 0x484848 } else { HOVER }))),
        );
    }
    (row.child(group), 80. + row_h)
}

impl Launcher {
    pub(super) fn settings_page(&self, mut page: Div, w: f32, cx: &mut Cx) -> (Div, f32) {
        let s = &self.studio;
        let prefs = &self.rt.prefs;
        let layout = Layout::new(w);
        let Layout { width, offset, .. } = layout;
        let current = s.settings_tab.min(TAB_COUNT - 1);
        let enter = if self.motion {
            motion::smooth(s.tab_enter)
        } else {
            1.
        };
        let mut d = rect(layout.x, offset + 9. * (1. - enter), width, 1.)
            .opacity(0.7 + 0.3 * enter)
            .child(label(0., 16., width, TABS[current].1, 23., BOLD, WHITE));
        if current == 2 && !prefs.disable_discovery {
            d = d.child(btn(
                "add-search-folder",
                width - 193.,
                -4.,
                193.,
                37.,
                "Добавить папку",
                "folder",
                A::Ui(Cmd::AddSearchFolder),
                cx,
            ));
        }
        if current == 3 {
            let folder_width = if width >= 480. { 185. } else { 107. };
            d = d.child(btn(
                "folder-choose",
                width - 132. - folder_width,
                -4.,
                folder_width,
                37.,
                if width >= 480. {
                    "Папка установки"
                } else {
                    "Папка"
                },
                "folder",
                A::Ui(Cmd::PickInstallFolder),
                cx,
            ));
            d = d.child(btn(
                "queue-open",
                width - 122.,
                -4.,
                122.,
                37.,
                "Очередь",
                "download",
                A::Go(P::Downloads),
                cx,
            ));
        }
        let description = match current {
            0 if width < 620. => "Одна библиотека для Steam и Epic Games.",
            5 if width < 505. => "Управление DASH с геймпада.",
            6 if width < 505. => "Чаты, заметки, руководства и достижения в игре.",
            _ => TABS[current].2,
        };
        d = d.child(label(0., 49., width, description, 14., REG, MUTED));
        let mut y = 74.;
        if current == 2 && !prefs.discovery_folders.is_empty() {
            for (index, path) in prefs.discovery_folders.iter().enumerate() {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                d = d.child(
                    panel(0., y, width, 64., 14.)
                        .child(glyph(18., 32., "folder", 19., SOFT))
                        .child(label(50., 21., width - 180., name, 15., MED, WHITE))
                        .child(label(
                            50.,
                            43.,
                            width - 180.,
                            path.to_string_lossy().to_string(),
                            13.,
                            REG,
                            MUTED,
                        ))
                        .child(btn(
                            format!("remove-search-{index}"),
                            width - 114.,
                            14.,
                            98.,
                            36.,
                            "Убрать",
                            "",
                            A::Ui(Cmd::RemoveSearchFolder(
                                index,
                                self.rt.session,
                                self.rt.revision,
                            )),
                            cx,
                        )),
                );
                y += 72.;
            }
            let note = if prefs.disable_discovery {
                "Автопоиск отключён. Папки сохранены."
            } else {
                "Если убрать папку из поиска, игры останутся на диске."
            };
            d = d.child(label(3., y + 11., width - 6., note, 14., REG, MUTED));
            y += 36.;
        }
        if current == 1 {
            let (selector, height) = controls::navigation(width, y, prefs.top_nav, cx);
            d = d.child(selector);
            y += height + 14.;
        }
        if current == 0 {
            let steam = &self.rt.steam;
            let (button, action) = if steam.id.is_some() {
                ("Отключить", A::Show(D::SignOut(Store::Steam)))
            } else if steam.busy {
                ("Отменить", A::Ui(Cmd::DisconnectSteam))
            } else {
                ("Войти", A::Ui(Cmd::ConnectSteam))
            };
            let status = if let Some(error) = steam.error {
                error.to_owned()
            } else if steam.busy {
                "Подключаемся к Steam…".into()
            } else if let Some(games) = &steam.games {
                format!(
                    "{} · {} в библиотеке",
                    if steam.name.is_empty() {
                        "Steam"
                    } else {
                        &steam.name
                    },
                    games.len()
                )
            } else if steam.connected() {
                "Получаем список игр…".into()
            } else {
                "Пароль или QR-код Steam Guard".into()
            };
            let qr = steam.qr.as_ref();
            let segments = steam.id.filter(|_| qr.is_none()).map(|owner| {
                steam_status_segments(
                    width,
                    owner,
                    steam.generation,
                    self.rt.accounts.steam_status(owner),
                    cx,
                )
            });
            let steam_h = if qr.is_some() {
                304.
            } else {
                segments.as_ref().map_or(82., |row| row.1)
            };
            let mut steam_row = account_row(
                width,
                Store::Steam,
                status,
                steam.error.is_some(),
                button,
                action,
                cx,
            );
            if let Some((buttons, _)) = segments {
                steam_row = steam_row.child(buttons);
            } else if let Some(qr) = qr {
                steam_row = steam_row
                    .child(rect(20., 84., 200., 200.).child(welcome::qr_code(qr.clone(), 190.)))
                    .child(label(
                        240.,
                        117.,
                        width - 257.,
                        "Вход со смартфона",
                        18.,
                        BOLD,
                        WHITE,
                    ))
                    .child(label(
                        240.,
                        157.,
                        width - 257.,
                        "Откройте сканер в Steam Guard.",
                        14.,
                        REG,
                        SOFT,
                    ))
                    .child(label(
                        240.,
                        188.,
                        width - 257.,
                        "Проверьте имя устройства DASH.",
                        14.,
                        REG,
                        SOFT,
                    ))
                    .child(label(
                        240.,
                        219.,
                        width - 257.,
                        "Подтверждайте только свой запрос.",
                        14.,
                        REG,
                        SOFT,
                    ));
            }
            let epic = &self.rt.egs;
            let (button, action) = if !epic.id.is_empty() {
                ("Отключить", A::Show(D::SignOut(Store::Epic)))
            } else if epic.waiting || epic.busy {
                ("Отменить", A::Ui(Cmd::EpicForget))
            } else {
                ("Войти", A::Ui(Cmd::EpicAccount))
            };
            let status = if let Some(error) = epic.error {
                error.to_owned()
            } else if epic.waiting {
                "Завершите вход в браузере".into()
            } else if epic.busy {
                "Получаем библиотеку Epic Games…".into()
            } else if let Some(data) = &epic.library {
                format!("{} · {} в библиотеке", data.name, data.games.len())
            } else {
                "Вход в окне DASH".into()
            };
            let epic_h = if epic.waiting { 151. } else { 82. };
            let mut epic_row = account_row(
                width,
                Store::Epic,
                status,
                epic.error.is_some(),
                button,
                action,
                cx,
            )
            .top(px(steam_h))
            .child(rect(19., 0., width - 38., 1.).bg(rgba(0xffffff12)));
            if epic.waiting {
                epic_row = epic_row
                    .child(label(
                        20.,
                        99.,
                        width - 211.,
                        "Скопируйте код или ответ страницы.",
                        14.,
                        REG,
                        WHITE,
                    ))
                    .child(label(
                        20.,
                        122.,
                        width - 211.,
                        "Вставляйте код только в DASH.",
                        14.,
                        REG,
                        SOFT,
                    ))
                    .child(chip(
                        "egs-paste",
                        width - 178.,
                        91.,
                        164.,
                        "Вставить код",
                        true,
                        A::Ui(Cmd::EpicPaste),
                        cx,
                    ));
            }
            let h = steam_h + epic_h;
            d = d.child(
                panel(0., y, width, h, 16.)
                    .child(steam_row.h(px(steam_h)))
                    .child(epic_row.h(px(epic_h))),
            );
            y += h + 14.;
        }
        let disk_label = prefs
            .install_drive
            .map(|d| {
                if prefs.install_folders.contains_key(&d) {
                    format!("Папка на {d}")
                } else {
                    format!("Диск {d}")
                }
            })
            .unwrap_or_else(|| "Спрашивать".into());
        let limit_label = prefs.download_limit_label();
        let steam = self.region.includes(Store::Steam);
        let epic = self.region.includes(Store::Epic);
        use Control::*;
        let mut rows: Vec<(&str, Control<'_>, A)> = match current {
            0 => vec![
                ("Кто играет?", Link("Все аккаунты"), A::Show(D::Players)),
                ("Игры и лицензии", Link("Обновить"), A::Ui(Cmd::Sync)),
                ("Мой профиль", Link("Открыть"), A::Go(P::Showcase)),
                (
                    "Статус игры в Steam",
                    Value(prefs.steam_playing.label()),
                    A::Ui(Cmd::PlayingVisibility),
                ),
            ],
            1 => vec![
                (
                    "Стартовая страница",
                    Value(LANDING[prefs.start_page.min(LANDING.len() - 1)].1),
                    A::Ui(Cmd::StartPage(true)),
                ),
                ("Плавные анимации", Switch(2), A::ToggleMotion),
                ("Подсветка в цвет игры", Switch(3), A::ToggleTint),
            ],
            5 => vec![
                ("Открыть Big Picture", Shortcut("F11"), A::Ui(Cmd::Couch)),
                (
                    "Запускать в Big Picture",
                    Switch(7),
                    A::Ui(Cmd::CouchStartup),
                ),
            ],
            6 => vec![
                ("Оверлей во время игры", Switch(8), A::Ui(Cmd::Overlay)),
                (
                    "Сочетание клавиш",
                    Shortcut(prefs.overlay_shortcut.label()),
                    A::Ui(Cmd::OverlayShortcut(true)),
                ),
                ("Сообщения в игре", Switch(10), A::Ui(Cmd::OverlayMessages)),
            ],
            7 => vec![
                (
                    "Уведомления вне игры",
                    Switch(16),
                    A::Ui(Cmd::ChatAlerts(self.rt.profile_key)),
                ),
                (
                    "Текст в уведомлениях",
                    Switch(17),
                    A::Ui(Cmd::ChatAlertPreview {
                        profile: self.rt.profile_key,
                        show: !prefs.chat_alert_preview,
                    }),
                ),
                (
                    "Заранее загружать недавние чаты Steam",
                    Switch(12),
                    A::Ui(Cmd::ChatPreload),
                ),
                (
                    "Хранить переписку Steam на этом ПК",
                    Switch(11),
                    A::Ui(Cmd::ChatCache),
                ),
                (
                    "Показывать, когда собеседник печатает",
                    Switch(13),
                    A::Ui(Cmd::ChatTyping),
                ),
            ],
            2 => {
                let mut list = vec![
                    (
                        "Автопоиск игр на диске",
                        Switch(4),
                        A::Ui(Cmd::AutoDiscover),
                    ),
                    ("Что нового", Switch(1), A::ToggleLibraryNews),
                    ("Скрытые игры", Link("Управление"), A::Show(D::Hidden)),
                ];
                if prefs.top_nav {
                    list.insert(1, ("Боковой список игр", Switch(0), A::ToggleBrowser))
                }
                if steam {
                    let (managed, probe) = crate::native::steam_runtime::is_installed_for_display();
                    if let Some(probe) = probe {
                        let task = cx.background_executor().spawn(async move { probe.run() });
                        cx.spawn(async move |weak, cx| {
                            if task.await {
                                let _ = weak.update(cx, |_, cx| cx.notify());
                            }
                        })
                        .detach();
                    }
                    list.extend([
                        (
                            "Закрывать Steam после игры",
                            Switch(19),
                            A::Ui(Cmd::SteamAutoClose),
                        ),
                        (
                            "Замораживать браузер Steam в игре",
                            Switch(20),
                            A::Ui(Cmd::SteamFreezeHelper),
                        ),
                        (
                            "Встроенный клиент Steam",
                            steam_module_control(managed),
                            A::Ui(Cmd::InstallSteamRuntime),
                        ),
                        (
                            "Кеш клиента Steam",
                            Link("Очистить"),
                            A::Ui(Cmd::ClearSteamCache),
                        ),
                    ]);
                    if managed == Some(true)
                        && !crate::native::steam_client::steam_service_installed()
                    {
                        list.push((
                            "Служба VAC (Steam Service)",
                            Link("Установить"),
                            A::Ui(Cmd::InstallSteamService),
                        ));
                    }
                }
                list
            }
            3 => vec![
                (
                    "Диск установки",
                    Value(&disk_label),
                    A::Ui(Cmd::InstallDrive(true)),
                ),
                (
                    "Лимит скорости",
                    Value(&limit_label),
                    A::Ui(Cmd::DownloadLimit(true)),
                ),
                (
                    "Загружать во время игры",
                    Switch(6),
                    A::Ui(Cmd::PauseWhilePlaying),
                ),
                ("Скорость сети в битах", Switch(14), A::Ui(Cmd::NetworkBits)),
                ("Проверять обновления игр", Switch(5), A::Ui(Cmd::AutoCheck)),
                (
                    "Автообновление игр",
                    Value(prefs.game_updates.label()),
                    A::Show(D::UpdatePolicy),
                ),
                (
                    "Загружать по расписанию",
                    Switch(9),
                    A::Ui(Cmd::DownloadSchedule),
                ),
            ],
            _ => vec![
                ("Баланс аккаунтов", Link("Посмотреть"), A::Show(D::Balances)),
                (
                    "Кошелёк Steam",
                    Link("Пополнить"),
                    A::Ui(Cmd::Balance(Store::Steam)),
                ),
                (
                    "Способы оплаты Epic Games",
                    Link("Управление"),
                    A::Ui(Cmd::Balance(Store::Epic)),
                ),
            ],
        };
        if current == 0
            && self.rt.epic_enabled
            && !self.rt.epic_live
            && !self.rt.epic_busy
            && self.epic_fallback_allowed(self.rt.egs.generation)
        {
            rows.insert(
                3,
                (
                    if width < 620. {
                        "Статусы друзей Epic Games"
                    } else {
                        "Статусы друзей через Epic Online Services"
                    },
                    Link("Подключить"),
                    A::Ui(Cmd::ConnectEpic),
                ),
            );
        }
        // Only show controls that affect a connected provider. The account
        // cards themselves stay available to connect another store.
        rows.retain(|(_, _, action)| match action {
            A::Ui(Cmd::Balance(store)) => self.region.includes(*store),
            A::Ui(Cmd::PlayingVisibility | Cmd::ChatPreload | Cmd::ChatCache | Cmd::ChatTyping) => {
                steam
            }
            _ => true,
        });
        if current == 7 && epic {
            rows.insert(
                2,
                (
                    "Загружать чаты Epic и отслеживать новые",
                    Switch(18),
                    A::Ui(Cmd::EpicChatAutoload {
                        profile: self.rt.profile_key,
                        enabled: !prefs.epic_chat_autoload(),
                    }),
                ),
            );
        }
        let show_calls = current == 7 && steam;
        if show_calls {
            rows.push((
                "Показывать входящие звонки Steam",
                Switch(15),
                A::Ui(Cmd::ChatIncoming),
            ));
        }
        if current == 7 {
            rows.push((
                if steam {
                    "Звуки чата и звонков"
                } else {
                    "Звуки чата"
                },
                Switch(21),
                A::Ui(Cmd::ChatSounds(self.rt.profile_key)),
            ));
        }
        let split = if current == 7 {
            2
        } else if current == 2 && steam {
            3 + usize::from(prefs.top_nav)
        } else if current == 3 {
            if steam {
                rows.insert(
                    4,
                    (
                        "Язык файлов Steam",
                        Value(prefs.steam_files(None).1),
                        A::Show(D::Languages(crate::install::language::Scope::global(
                            self.rt.profile_key,
                        ))),
                    ),
                );
                5
            } else {
                4
            }
        } else {
            rows.len()
        };
        let row_h = 56.;
        let mid = row_h / 2.;
        let count = rows.len();
        let mut group = panel(0., y, width, row_h * split as f32, 16.).overflow_hidden();
        for (idx, (title, control, action)) in rows.into_iter().enumerate() {
            if idx == split {
                d = d.child(group);
                y += row_h * split as f32 + 14.;
                group = panel(0., y, width, row_h * (count - split) as f32, 16.).overflow_hidden();
            }
            let top = (if idx >= split { idx - split } else { idx }) as f32 * row_h;
            // GPUI's overflow clip is rectangular. Round the hover fill itself
            // and inset it inside the panel's one-pixel border.
            let first = idx == 0 || idx == split;
            let last = idx + 1 == split || idx + 1 == count;
            let mut row = rect(0., top, width - 2., if last { row_h - 2. } else { row_h })
                .when(first, |d| d.rounded_t(px(15.)))
                .when(last, |d| d.rounded_b(px(15.)));
            if !first {
                row = row.child(rect(19., 0., width - 38., 1.).bg(rgba(0xffffff0f)));
            }
            let disabled = matches!(control, Checking)
                || matches!(action, A::Ui(Cmd::ChatAlertPreview { .. })) && prefs.disable_chat_alerts;
            let note = match action {
                A::Ui(Cmd::PauseWhilePlaying) if prefs.pause_while_playing => {
                    Some(if width < 510. {
                        "Для загрузки нажмите «Продолжить»."
                    } else {
                        "Пауза до выхода из игры. Для загрузки нажмите «Продолжить»."
                    })
                }
                A::Ui(Cmd::PauseWhilePlaying) => Some("Игра не ставит очередь DASH на паузу."),
                A::Ui(Cmd::AutoDiscover) => Some("Games, GOG Games, Xbox и добавленные папки."),
                A::Ui(Cmd::ChatAlerts(_)) => Some("В DASH и на рабочем столе."),
                A::Ui(Cmd::ChatSounds(_)) => Some("В режиме «Не беспокоить» сигналы отключены."),
                A::Ui(Cmd::ChatAlertPreview { .. }) if disabled => {
                    Some("Сначала включите уведомления.")
                }
                A::Ui(Cmd::ChatAlertPreview { .. }) => {
                    Some("Показывать имя отправителя и текст вне игры.")
                }
                A::Ui(Cmd::EpicChatAutoload { .. }) => {
                    Some("Только выбранный чат, без отправки текста фильтрам Epic.")
                }
                A::Ui(Cmd::OverlayMessages) => Some("Steam и Epic Games. Имя и текст скрыты."),
                A::Ui(Cmd::SteamAutoClose) => Some("Закрывает Steam, если его запустил DASH и синхронизация завершена. Уже открытый Steam останется запущенным."),
                A::Ui(Cmd::SteamFreezeHelper) => {
                    Some("Через 20 секунд освобождает память встроенного клиента.")
                }
                A::Ui(Cmd::ClearSteamCache) => {
                    Some("HTTP-кеш, логи и дампы. Игры не затрагиваются.")
                }
                A::Ui(Cmd::InstallSteamRuntime) => {
                    Some("Скачивается с серверов Valve в папку DASH без установщика.")
                }
                A::Ui(Cmd::InstallSteamService) => {
                    Some("Нужна для античита VAC (CS2, Deadlock) на чистой Windows.")
                }
                _ => None,
            };
            if let Some(detail) = note {
                row = row.child(label(20., 39., width - 107., detail, 13., REG, MUTED));
            }
            row = row.child(label(
                20.,
                if note.is_some() { 18. } else { mid },
                width
                    - if matches!(control, Switch(_)) {
                        107.
                    } else {
                        220.
                    },
                title,
                16.,
                MED,
                WHITE,
            ));
            row = match control {
                Checking => row.child(
                    label(width - 197., mid, 151., "Проверяем…", 15., MED, SOFT)
                        .text_align(TextAlign::Right),
                ),
                Switch(id) => {
                    let t = motion::smooth(s.switches[id]);
                    let base = (70. + 172. * t) as u32;
                    let knob = (241. - 211. * t) as u32;
                    row.child(
                        rect(width - 66., mid - 13., 46., 26.)
                            .rounded_full()
                            .bg(rgb(base * 0x010101))
                            .child(
                                rect(3. + 20. * t, 3., 20., 20.)
                                    .rounded_full()
                                    // The thumb and track pass through the
                                    // same grey halfway through a toggle.
                                    .border_1()
                                    .border_color(rgba(0x00000045))
                                    .bg(rgb(knob * 0x010101)),
                            ),
                    )
                }
                Value(text) | Link(text) | Shortcut(text) => {
                    let value = if matches!(control, Shortcut(_)) {
                        let key_w = if matches!(action, A::Ui(Cmd::Couch)) {
                            52.
                        } else {
                            112.
                        };
                        rect(width - key_w - 46., mid - 15., key_w, 30.)
                            .rounded(px(8.))
                            .bg(rgb(0x393939))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(font(text, 14., MED, WHITE))
                    } else {
                        label(width - 197., mid, 151., text, 15., MED, SOFT)
                            .text_align(TextAlign::Right)
                    };
                    let symbol = if matches!(control, Value(_))
                        || matches!(action, A::Ui(Cmd::OverlayShortcut(_)))
                    {
                        "right"
                    } else if matches!(action, A::Ui(Cmd::Balance(_))) {
                        "external"
                    } else {
                        "arrow"
                    };
                    row.child(value)
                        .child(glyph(width - 35., mid, symbol, 16., MUTED))
                }
            };
            group = if disabled {
                group.child(row.opacity(0.80))
            } else {
                let id = match action {
                    A::Ui(Cmd::EpicChatAutoload { profile, .. }) => {
                        format!("setting-epic-chat-{profile}")
                    }
                    _ => format!("setting-{current}-{idx}"),
                };
                group.child(click(id, row, action, cx).hover(|e| e.bg(rgb(HOVER))))
            };
        }
        y += (if count == split { count } else { count - split }) as f32 * row_h + 14.;
        d = d.child(group);
        if current == 0 && steam {
            use crate::library::GamePresence;
            let info = match prefs.steam_playing {
                GamePresence::Primary => "Только игры, запущенные с основного аккаунта Steam.",
                GamePresence::Hidden => "DASH не сообщает Steam, во что вы играете.",
                GamePresence::LaunchOwner => "Игру видят друзья выбранного при запуске аккаунта.",
            };
            d = d.child(controls::note(
                width,
                y,
                "lock",
                info,
                "У клиента Steam свои настройки видимости игры.",
            ));
            y += 62.;
        }
        if current == 3 && prefs.schedule.enabled {
            let (start, end) = prefs.schedule.bounds();
            let compact = width < 600.;
            let tw = if compact { width } else { (width - 1.) / 2. };
            let height = if compact { 128. } else { 64. };
            let mut slot = panel(0., y, width, height, 16.).child(
                if compact {
                    rect(19., 63., width - 38., 1.)
                } else {
                    rect(tw, 15., 1., 34.)
                }
                .bg(rgba(0xffffff12)),
            );
            for (end, name, minute) in [(false, "Начало", start), (true, "Конец", end)] {
                let x = if end && !compact { tw + 1. } else { 0. };
                let top = if end && compact { 64. } else { 0. };
                slot = slot
                    .child(label(x + 20., top + 32., tw - 210., name, 16., MED, SOFT))
                    .child(
                        label(
                            x + tw - 145.,
                            top + 32.,
                            90.,
                            crate::install::Schedule::time(minute),
                            18.,
                            BOLD,
                            WHITE,
                        )
                        .text_align(TextAlign::Center),
                    );
                for (forward, left, icon) in [(false, tw - 181., "left"), (true, tw - 55., "right")]
                {
                    slot = slot.child(btn(
                        format!("hour-{end}-{forward}"),
                        x + left,
                        top + 14.,
                        36.,
                        36.,
                        "",
                        icon,
                        A::Ui(Cmd::ScheduleTime { end, forward }),
                        cx,
                    ));
                }
            }
            d = d.child(slot).child(label(
                4.,
                y + height + 22.,
                width - 8.,
                if start < end {
                    "Ежедневно по местному времени"
                } else {
                    "Окончание на следующий день · Местное время"
                },
                14.,
                REG,
                MUTED,
            ));
            y += height + 48.;
        }
        if current == 3 && !prefs.install_folders.is_empty() {
            d = d.child(label(
                0.,
                y + 15.,
                width,
                "Папки для новых игр",
                19.,
                BOLD,
                WHITE,
            ));
            y += 46.;
            for (drive, path) in &prefs.install_folders {
                d = d.child(
                    panel(0., y, width, 64., 14.)
                        .child(glyph(18., 32., "folder", 19., SOFT))
                        .child(label(
                            50.,
                            32.,
                            width - 188.,
                            path.to_string_lossy().to_string(),
                            15.,
                            MED,
                            WHITE,
                        ))
                        .child(btn(
                            format!("reset-folder-{drive}"),
                            width - 116.,
                            14.,
                            100.,
                            36.,
                            "Сбросить",
                            "",
                            A::Ui(Cmd::ResetInstallFolder(*drive)),
                            cx,
                        )),
                );
                y += 72.;
            }
            d = d.child(label(
                3.,
                y + 11.,
                width - 6.,
                "Сброс папки не перемещает установленные игры.",
                14.,
                REG,
                MUTED,
            ));
            y += 36.;
        }
        if current == 5 {
            d = d.child(controls::interface_volume(self, width, y, cx));
            y += 78.;
            let (card, height) = controls::controller(self, width, y, cx);
            d = d.child(card);
            y += height + 16.;
        }
        if current == 6 && !prefs.disable_overlay {
            d = d.child(controls::note(
                width,
                y,
                "info",
                self.rt.overlay.status(),
                if prefs.overlay_messages {
                    "Пока видно уведомление, сочетание клавиш открывает чат."
                } else {
                    "Нажмите те же клавиши ещё раз, чтобы вернуться в игру."
                },
            ));
            y += 62.;
        }
        if show_calls {
            let (summary, detail) = if prefs.disable_chat_cache {
                (
                    "История переписки остаётся в Steam.",
                    "DASH не хранит копию на этом ПК.",
                )
            } else {
                (
                    "До 32 сообщений за 7 дней в каждом из 6 чатов.",
                    "При отключении DASH удалит локальную копию.",
                )
            };
            d = d.child(controls::note(width, y, "lock", summary, detail));
            y += 62.;
        }
        if current == 7 {
            d = d.child(controls::note(
                width,
                y,
                "bell-off",
                "Колокольчик в чате управляет уведомлениями от друга.",
                if steam {
                    "Счётчик сообщений и входящие звонки останутся."
                } else {
                    "Счётчик непрочитанных сообщений останется."
                },
            ));
            y += 62.;
        }
        if show_calls {
            let (summary, detail) = if prefs.hide_incoming_calls {
                (
                    "DASH скрывает звонки, не отклоняя их.",
                    "На другом устройстве можно ответить в Steam.",
                )
            } else {
                (
                    "Входящий звонок не включает микрофон.",
                    "Чтобы начать разговор, нажмите «Ответить».",
                )
            };
            d = d.child(controls::note(width, y, "steam", summary, detail));
            y += 62.;
        }
        if current == 4 {
            d = d.child(label(
                0.,
                y + 8.,
                width,
                "Курсы валют · ExchangeRate-API · www.exchangerate-api.com",
                13.,
                REG,
                MUTED,
            ));
            y += 28.;
        }
        if current == 0 && self.rt.updater.state != crate::update::State::Off {
            d = d.child(self.app_update_panel(y, width, cx));
            y += 82.;
        }
        let end = (offset + y).max(112. + layout.nav_height() + 12.);
        page = layout
            .navigation(page, current, self.scroll, end, cx)
            .child(d)
            .child(rect(0., end + 10., w, 1.).bg(rgba(0xffffff12)))
            .child(
                rect(0., end + 29., w, 24.)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(
                        svg()
                            .path("dash-srez.svg")
                            .w(px(86.))
                            .h(px(20.))
                            .text_color(rgb(SOFT)),
                    )
                    .child(font(env!("CARGO_PKG_VERSION"), 13., MED, MUTED))
                    .child(div().w(px(1.)).h(px(14.)).bg(rgb(EDGE)))
                    .child(font("by goshkow", 13., REG, MUTED)),
            );
        (page, end + 86.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn steam_module_waits_for_the_first_background_result() {
        assert!(matches!(steam_module_control(None), Control::Checking));
        assert!(matches!(
            steam_module_control(Some(false)),
            Control::Link("Установить")
        ));
        assert!(matches!(
            steam_module_control(Some(true)),
            Control::Value("Установлен")
        ));
    }

    #[test]
    fn settings_navigation_fits_narrow_and_wide_content() {
        let mut order = ORDER;
        order.sort_unstable();
        assert_eq!(order, std::array::from_fn(|i| i));
        for w in [488., 680., 845., 846., 1024., 1344., 2048., 3010.] {
            let l = Layout::new(w);
            assert!((l.width + l.x - w).abs() < 0.1);
            let mut last = (0., 0.);
            for n in 0..ORDER.len() {
                let [x, y, tw] = l.tab(n, 0.);
                assert!(x >= 0. && tw >= 110. && x + tw <= l.nav + 0.1);
                assert!(y + 40. <= l.nav_height());
                assert!(n == 0 || x >= last.0 || y >= last.1);
                last = (x + tw, y + 40.);
                if l.compact {
                    assert!(102. + y + 40. < l.offset);
                } else {
                    assert!(x + tw < l.x);
                }
            }
        }
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn epic_only_downloads_omit_the_steam_file_language_row(cx: &mut gpui::TestAppContext) {
        use crate::library::Region;
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |app, cx| {
            app.demo = true;
            app.command(Cmd::SettingsTab(3), cx);
            app.region = Region::for_store(Store::Epic);
            let (_, epic) = app.settings_page(div(), 640., cx);
            app.region = Region::for_store(Store::Steam);
            let (_, steam) = app.settings_page(div(), 640., cx);
            app.region = Region::default();
            let (_, both) = app.settings_page(div(), 640., cx);
            assert_eq!(steam, both);
            assert_eq!(steam - epic, 56.);
            for (tab, hidden) in [
                (0, 56. + 62.),
                // Steam adds auto-close, browser suspension, the client and cache.
                (2, 4. * 56. + 14.),
                (4, 56.),
                (7, 4. * 56. + 124.),
            ] {
                app.command(Cmd::SettingsTab(tab), cx);
                app.region = Region::for_store(Store::Epic);
                let (_, epic) = app.settings_page(div(), 640., cx);
                app.region = Region::default();
                let (_, both) = app.settings_page(div(), 640., cx);
                assert_eq!(both - epic, hidden, "settings tab {tab}");
            }
            app.command(Cmd::SettingsTab(3), cx);
            app.command(Cmd::DownloadLimit(true), cx);
            assert_eq!(app.rt.prefs.download_mbps, 1);
            app.command(Cmd::NetworkBits, cx);
            assert_eq!(app.rt.prefs.download_limit_label(), "8 Мбит/с");
            app.command(Cmd::NetworkBits, cx);
            assert_eq!(app.rt.prefs.download_limit_label(), "1 МБ/с");
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn settings_content_includes_stacked_schedule_and_account_challenge(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |app, cx| {
            app.demo = true;
            app.page = P::Settings;
            app.rt.steam.id = None;
            app.rt.steam.qr = None;
            app.rt.prefs.schedule.enabled = false;
            for w in [488., 845., 846., 904., 1344.] {
                let layout = Layout::new(w);
                for tab in ORDER {
                    app.studio.settings_tab = tab;
                    let (_, height) = app.settings_page(div(), w, cx);
                    assert!(height.is_finite() && height > layout.offset);
                    match tab {
                        0 => {
                            app.rt.steam.qr = crate::accounts::qr_image("offline test");
                            let (_, challenge) = app.settings_page(div(), w, cx);
                            assert!(challenge > height + 190.);
                            app.rt.steam.qr = None;
                        }
                        3 => {
                            app.rt.prefs.schedule.enabled = true;
                            let (_, expanded) = app.settings_page(div(), w, cx);
                            let rows = if layout.width < 600. { 2. } else { 1. };
                            assert_eq!(expanded - height, 64. * rows + 48.);
                            app.rt.prefs.schedule.enabled = false;
                        }
                        7 => {
                            let calls = app.region.includes(Store::Steam);
                            let rows = if calls { 7. } else { 3. }
                                + if app.region.includes(Store::Epic) {
                                    1.
                                } else {
                                    0.
                                };
                            let notes = if calls { 3. } else { 1. };
                            assert!(height >= layout.offset + 74. + 56. * rows + 28. + 62. * notes);
                            app.rt.prefs.disable_chat_alerts = true;
                            assert_eq!(app.settings_page(div(), w, cx).1, height);
                            app.rt.prefs.disable_chat_alerts = false;
                        }
                        _ => {}
                    }
                }
            }
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn download_during_game_switch_maps_saved_pause_in_both_layouts(cx: &mut gpui::TestAppContext) {
        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut a = Launcher::new(cx.focus_handle(), std::time::Instant::now());
            a.motion = false;
            a.rt.prefs.top_nav = true;
            a.rt.prefs.pause_while_playing = true;
            a.command(Cmd::SettingsTab(3), cx);
            a
        });
        for (width, enabled) in [(820., true), (1440., false)] {
            ui.simulate_resize(gpui::size(px(width), px(900.)));
            ui.run_until_parked();
            let pos = app.read_with(ui, |a, _| {
                let layout = Layout::new(width - 2. * a.studio.pad);
                let y = a.studio.inset[1] + layout.offset + 74. + 2. * 56. + 28.;
                gpui::point(px(width - a.studio.pad - 45.), px(y))
            });
            ui.simulate_click(pos, Default::default());
            ui.run_until_parked();
            app.read_with(ui, |a, _| {
                assert_eq!(!a.rt.prefs.pause_while_playing, enabled);
                assert_eq!(a.studio.switches[6], if enabled { 1. } else { 0. });
            });
        }
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn epic_chat_switch_works_in_both_layouts_and_ignores_stale_profiles(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut a = Launcher::new(cx.focus_handle(), std::time::Instant::now());
            a.motion = false;
            a.rt.prefs.top_nav = true;
            a.rt.prefs.disable_chat_alerts = true;
            a.rt.prefs.disable_chat_preload = true;
            a.command(Cmd::SettingsTab(7), cx);
            a
        });
        for (width, enabled) in [(820., false), (1440., true)] {
            ui.simulate_resize(gpui::size(px(width), px(900.)));
            ui.run_until_parked();
            let pos = app.read_with(ui, |a, _| {
                let layout = Layout::new(width - 2. * a.studio.pad);
                let y = a.studio.inset[1] + layout.offset + 74. + 2. * 56. + 14. + 28.;
                gpui::point(px(width - a.studio.pad - 45.), px(y))
            });
            ui.simulate_click(pos, Default::default());
            ui.run_until_parked();
            app.read_with(ui, |a, _| {
                assert_eq!(a.rt.prefs.epic_chat_autoload(), enabled);
                assert_eq!(a.studio.switches[18], if enabled { 1. } else { 0. });
                assert!(a.rt.prefs.disable_chat_alerts && a.rt.prefs.disable_chat_preload);
            });
        }
        app.update(ui, |a, cx| {
            let off = Cmd::EpicChatAutoload {
                profile: a.rt.profile_key,
                enabled: false,
            };
            a.rt.loading = true;
            a.command(off, cx);
            assert!(a.rt.prefs.epic_chat_autoload());
            a.rt.loading = false;
            a.rt.profile_key ^= 1;
            a.command(off, cx);
            assert!(a.rt.prefs.epic_chat_autoload());
        });
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn settings_actions_are_profile_scoped_and_survive_navigation(cx: &mut gpui::TestAppContext) {
        use crate::controls::{Change, Level, Symbols};
        use gpui::AppContext;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |app, cx| {
            app.demo = true;
            app.command(Cmd::SettingsTab(5), cx);
            app.command(Cmd::CouchVolume(false), cx);
            app.command(Cmd::Controls(Change::Symbols(Symbols::PlayStation)), cx);
            app.command(Cmd::Controls(Change::Sensitivity(Level::Low)), cx);
            app.command(Cmd::Controls(Change::Repeat(Level::High)), cx);
            app.command(Cmd::SettingsTab(6), cx);
            let previous = app.rt.prefs.overlay_shortcut;
            app.command(Cmd::OverlayShortcut(true), cx);
            assert_eq!(app.rt.prefs.overlay_shortcut, previous.next());
            app.command(Cmd::SettingsTab(7), cx);
            assert_eq!(app.studio.settings_tab, 7);
            app.command(Cmd::ChatCache, cx);
            app.command(Cmd::ChatTyping, cx);
            app.command(Cmd::ChatPreload, cx);
            assert!(!app.rt.prefs.hide_incoming_calls);
            app.command(Cmd::ChatIncoming, cx);
            let p = &app.rt.prefs;
            assert!(p.hide_incoming_calls);
            assert!(p.disable_chat_cache && p.hide_typing && p.disable_chat_preload);
            assert_eq!(p.controls.symbols, Symbols::PlayStation);
            assert_eq!(p.controls.repeat, Level::High);
            assert_eq!(p.controls.sensitivity, Level::Low);
            app.command(Cmd::Controls(Change::Reset), cx);
            assert!(app.rt.prefs.hide_incoming_calls);
            app.command(Cmd::ChatIncoming, cx);
            assert!(!app.rt.prefs.hide_incoming_calls);
            assert!(app.rt.prefs.disable_chat_cache);
            assert_eq!(app.rt.prefs.controls, Default::default());
            assert_eq!(app.rt.prefs.couch_volume(), 30);
            assert_eq!(app.rt.prefs.overlay_shortcut, previous.next());
        });
    }
}
