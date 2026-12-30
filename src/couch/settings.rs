//! Native controller preferences. A sheet holds the actions and values painted
//! together, including the account and session they belong to. Only desktop-only
//! operations (sign-in, folder picker, etc.) explicitly leave Big Picture.
use super::*;
use crate::{
    controls::{Change, Level::*, Symbols},
    install::{language, Schedule, UpdatePolicy},
    library::GamePresence,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Binding {
    session: u64,
    profile: u64,
    user: u64,
    steam: u64,
    epic: u64,
}

impl Binding {
    pub(super) fn new(app: &Launcher) -> Self {
        let r = &app.rt;
        Self {
            session: r.session,
            profile: r.profile_key,
            user: r.user,
            steam: r.steam.generation,
            epic: r.egs.generation,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Group {
    Pad,
    Appearance,
    Downloads,
    Schedule,
    Overlay,
    Chats,
    Accounts,
}
impl Group {
    pub const ALL: [Self; 7] = [
        Self::Pad,
        Self::Appearance,
        Self::Downloads,
        Self::Schedule,
        Self::Overlay,
        Self::Chats,
        Self::Accounts,
    ];
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Pad => ("game", "Геймпад"),
            Self::Appearance => ("grid", "Интерфейс"),
            Self::Downloads => ("download", "Загрузки"),
            Self::Schedule => ("clock", "Расписание"),
            Self::Overlay => ("max", "Оверлей"),
            Self::Chats => ("people", "Общение"),
            Self::Accounts => ("person", "Аккаунты"),
        }
    }

    pub fn step(self, forward: bool) -> Self {
        let count = Self::ALL.len();
        let at = Self::ALL
            .iter()
            .position(|v| *v == self)
            .unwrap_or_default();
        Self::ALL[(at + if forward { 1 } else { count - 1 }) % count]
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Press {
    Section(Group),
    Step(usize, bool),
}

#[derive(Clone, Copy)]
pub(crate) enum Pick {
    Language,
    Updates,
    Status,
    ChatCache,
    Reset,
}
#[derive(Clone, Copy)]
pub(crate) enum Edit {
    Toggle(A, bool),
    Step(Cmd, Cmd),
    Pick(Pick),
    Apply(Cmd),
    Presence(GamePresence),
    Desktop(Cmd),
    Activate(u64),
    Cancel,
    None,
}

impl Edit {
    pub fn hint(self) -> &'static str {
        match self {
            Self::Toggle(_, on) => {
                if on {
                    "Выключить"
                } else {
                    "Включить"
                }
            }
            Self::Step(..) => "Изменить",
            Self::Desktop(_) => "В основное окно",
            Self::Activate(_) => "Переключить",
            Self::Cancel => "Отмена",
            _ => "Выбрать",
        }
    }
}

pub(crate) struct Detail {
    pub note: String,
    pub value: String,
    pub checked: bool,
    pub avatar: Option<std::path::PathBuf>,
    pub account_slot: Option<u64>,
}

pub(crate) struct Panel {
    pub group: Group,
    menu: bool,
    parent: Option<usize>,
    pub rows: Vec<Detail>,
    pub loading: bool,
    slots: Vec<(u64, bool, bool)>,
}

impl Panel {
    pub fn nested(&self) -> bool {
        self.parent.is_some()
    }
}

struct Builder {
    panel: Panel,
    sheet: Sheet,
}
impl Builder {
    fn new(app: &Launcher, group: Group, menu: bool) -> Self {
        let mut sheet = Sheet::new(group.label().1, "");
        sheet.binding = Some(Binding::new(app));
        Self {
            sheet,
            panel: Panel {
                group,
                menu,
                parent: None,
                rows: Vec::new(),
                loading: app.rt.loading,
                slots: Vec::new(),
            },
        }
    }
    fn row(
        &mut self,
        icon: &'static str,
        title: impl Into<String>,
        note: impl Into<String>,
        value: impl Into<String>,
        edit: Edit,
    ) {
        self.sheet.push(icon, title, Order::Preference(edit));
        self.panel.rows.push(Detail {
            note: note.into(),
            value: value.into(),
            checked: false,
            avatar: None,
            account_slot: None,
        });
    }
    fn toggle(&mut self, title: &str, note: &str, on: bool, action: A) {
        self.row("check", title, note, "", Edit::Toggle(action, on));
    }
    fn option(&mut self, title: &str, note: &str, checked: bool, edit: Edit) {
        self.row("check", title, note, "", edit);
        if checked {
            self.sheet.selected = self.panel.rows.len() - 1;
            self.panel.rows.last_mut().unwrap().checked = true;
        }
    }
    fn finish(mut self) -> Sheet {
        self.sheet.settings = Some(Box::new(self.panel));
        self.sheet
    }
}

fn control<T: Copy + PartialEq>(
    current: T,
    options: [(T, &'static str); 3],
    f: fn(T) -> Change,
) -> (&'static str, Edit) {
    let n = options
        .iter()
        .position(|v| v.0 == current)
        .unwrap_or_default();
    let cmd = |i: usize| Cmd::Controls(f(options[i].0));
    (options[n].1, Edit::Step(cmd((n + 2) % 3), cmd((n + 1) % 3)))
}

impl Launcher {
    pub(crate) fn couch_settings(&mut self, group: Group, selected: usize, menu: bool) {
        let mut b = Builder::new(self, group, menu);
        let p = &self.rt.prefs;
        match group {
            Group::Pad => {
                let pad = p.controls;
                let (name, edit) = control(
                    pad.symbols,
                    [
                        (Symbols::Auto, "Авто"),
                        (Symbols::Xbox, "Xbox"),
                        (Symbols::PlayStation, "PlayStation"),
                    ],
                    Change::Symbols,
                );
                b.row(
                    "game",
                    "Значки кнопок",
                    "В режиме «Авто» подсказки следуют за геймпадом.",
                    name,
                    edit,
                );
                let (name, edit) = control(
                    pad.sensitivity,
                    [(Low, "Низкая"), (Standard, "Средняя"), (High, "Высокая")],
                    Change::Sensitivity,
                );
                b.row(
                    "move",
                    "Чувствительность стика",
                    "Чем выше, тем меньше нужно отклонять стик.",
                    name,
                    edit,
                );
                let (name, edit) = control(
                    pad.repeat,
                    [(Low, "Медленно"), (Standard, "Обычно"), (High, "Быстро")],
                    Change::Repeat,
                );
                b.row(
                    "clock",
                    "Повтор при удержании",
                    "Скорость перемещения по меню и спискам.",
                    name,
                    edit,
                );
                b.row(
                    if p.couch_volume() == 0 {
                        "volume-off"
                    } else {
                        "volume"
                    },
                    "Звуки меню",
                    "Громкость переходов и выбора в Big Picture.",
                    p.couch_volume_label(),
                    Edit::Step(Cmd::CouchVolume(false), Cmd::CouchVolume(true)),
                );
                b.toggle(
                    "Запускать в Big Picture",
                    "Открывать DASH сразу на весь экран.",
                    p.startup_couch,
                    A::Ui(Cmd::CouchStartup),
                );
                b.row(
                    "history",
                    "Сбросить управление",
                    "Вернуть исходные значки, чувствительность и повтор.",
                    "",
                    Edit::Pick(Pick::Reset),
                );
            }
            Group::Appearance => {
                b.toggle(
                    "Плавные анимации",
                    "Переходы между экранами и карточками игр.",
                    self.motion,
                    A::ToggleMotion,
                );
                b.toggle(
                    "Подсветка в цвет игры",
                    "Подбирать цвет фона по обложке.",
                    self.tint,
                    A::ToggleTint,
                );
                b.row(
                    "home",
                    "Стартовая страница",
                    "Первый раздел в обычном окне DASH.",
                    LANDING[p.start_page.min(LANDING.len() - 1)].1,
                    Edit::Step(Cmd::StartPage(false), Cmd::StartPage(true)),
                );
                b.toggle(
                    "Навигация сверху",
                    "В обычном окне меню можно вернуть налево.",
                    p.top_nav,
                    A::TopNav,
                );
                b.toggle(
                    "Что нового",
                    "Показывать новости игр в библиотеке.",
                    !p.hide_library_news,
                    A::ToggleLibraryNews,
                );
            }
            Group::Downloads => {
                b.row(
                    "download",
                    "Лимит скорости",
                    "Общий предел для загрузок в DASH.",
                    p.download_limit_label(),
                    Edit::Step(Cmd::DownloadLimit(false), Cmd::DownloadLimit(true)),
                );
                b.toggle(
                    "Загружать во время игры",
                    if p.pause_while_playing {
                        "Пауза до выхода из игры. Для загрузки нажмите «Продолжить»."
                    } else {
                        "Игра не ставит очередь DASH на паузу."
                    },
                    !p.pause_while_playing,
                    A::Ui(Cmd::PauseWhilePlaying),
                );
                b.row(
                    "disk",
                    "Диск установки",
                    "Где по умолчанию устанавливать новые игры.",
                    p.install_drive
                        .map_or_else(|| "Авто".to_owned(), |v| format!("Диск {v}")),
                    Edit::Step(Cmd::InstallDrive(false), Cmd::InstallDrive(true)),
                );
                if self.region.includes(Store::Steam) {
                    b.row(
                        "steam",
                        "Язык файлов Steam",
                        "Используется, если для игры не выбран свой язык.",
                        p.steam_files(None).1,
                        Edit::Pick(Pick::Language),
                    );
                }
                b.toggle(
                    "Проверять обновления игр",
                    "При отключении обновления ставятся вручную.",
                    !p.disable_update_scan,
                    A::Ui(Cmd::AutoCheck),
                );
                b.row(
                    "bolt",
                    "Автообновление игр",
                    "Какие обновления DASH скачает без запроса.",
                    p.game_updates.label(),
                    Edit::Pick(Pick::Updates),
                );
                b.toggle(
                    "Скорость сети в битах",
                    "Меняет единицы скорости и лимита. Диск остаётся в байтах.",
                    p.network_bits,
                    A::Ui(Cmd::NetworkBits),
                );
            }
            Group::Schedule => {
                let (start, end) = p.schedule.bounds();
                b.toggle(
                    "Загружать по расписанию",
                    "Ограничить время загрузки по часам этого ПК.",
                    p.schedule.enabled,
                    A::Ui(Cmd::DownloadSchedule),
                );
                for (end_flag, title, note, time) in [
                    (
                        false,
                        "Начало",
                        "Когда можно начинать и возобновлять загрузки.",
                        start,
                    ),
                    (
                        true,
                        "Окончание",
                        "Загрузки встанут на паузу до следующего интервала.",
                        end,
                    ),
                ] {
                    let step = |forward| Cmd::ScheduleTime {
                        end: end_flag,
                        forward,
                    };
                    b.row(
                        "clock",
                        title,
                        note,
                        Schedule::time(time),
                        Edit::Step(step(false), step(true)),
                    );
                }
            }
            Group::Overlay => {
                b.toggle(
                    "Оверлей во время игры",
                    "Открывать панель DASH поверх игры.",
                    !p.disable_overlay,
                    A::Ui(Cmd::Overlay),
                );
                b.row(
                    "grid",
                    "Сочетание клавиш",
                    "Показать или скрыть панель во время игры.",
                    p.overlay_shortcut.label(),
                    Edit::Step(Cmd::OverlayShortcut(false), Cmd::OverlayShortcut(true)),
                );
                b.toggle(
                    "Сообщения в игре",
                    "Steam и Epic Games. Имя и текст скрыты.",
                    p.overlay_messages,
                    A::Ui(Cmd::OverlayMessages),
                );
            }
            Group::Chats => {
                b.toggle(
                    "Уведомления вне игры",
                    "В DASH и на рабочем столе.",
                    !p.disable_chat_alerts,
                    A::Ui(Cmd::ChatAlerts(self.rt.profile_key)),
                );
                if p.disable_chat_alerts {
                    b.row(
                        "lock",
                        "Текст в уведомлениях",
                        "Сначала включите уведомления.",
                        "Скрыт",
                        Edit::None,
                    );
                } else {
                    b.toggle(
                        "Текст в уведомлениях",
                        "Показывать имя отправителя и текст вне игры.",
                        p.chat_alert_preview,
                        A::Ui(Cmd::ChatAlertPreview {
                            profile: self.rt.profile_key,
                            show: !p.chat_alert_preview,
                        }),
                    );
                }
                b.toggle(
                    "Недавние чаты Steam",
                    "Загружать переписку заранее.",
                    !p.disable_chat_preload,
                    A::Ui(Cmd::ChatPreload),
                );
                if p.disable_chat_cache {
                    b.toggle(
                        "Хранить переписку на ПК",
                        "Сохранять локальную копию сообщений Steam.",
                        false,
                        A::Ui(Cmd::ChatCache),
                    );
                } else {
                    b.row(
                        "lock",
                        "Хранить переписку на ПК",
                        "При отключении локальная копия будет удалена.",
                        "Включено",
                        Edit::Pick(Pick::ChatCache),
                    );
                }
                if self.region.includes(Store::Epic) {
                    b.toggle(
                        "Загружать чаты Epic и отслеживать новые",
                        "Только выбранный чат, без отправки текста фильтрам Epic.",
                        p.epic_chat_autoload(),
                        A::Ui(Cmd::EpicChatAutoload {
                            profile: self.rt.profile_key,
                            enabled: !p.epic_chat_autoload(),
                        }),
                    );
                }
                b.toggle(
                    "Индикатор набора",
                    "Показывать, когда собеседник печатает.",
                    !p.hide_typing,
                    A::Ui(Cmd::ChatTyping),
                );
                if self.region.includes(Store::Steam) {
                    b.toggle(
                        "Показывать входящие звонки Steam",
                        if p.hide_incoming_calls {
                            "DASH скрывает звонки, не отклоняя их в Steam."
                        } else {
                            "Микрофон включится, когда вы ответите."
                        },
                        !p.hide_incoming_calls,
                        A::Ui(Cmd::ChatIncoming),
                    );
                    b.row(
                        "steam",
                        "Статус игры в Steam",
                        "От какого аккаунта сообщать о запусках.",
                        p.steam_playing.label(),
                        Edit::Pick(Pick::Status),
                    );
                }
                b.toggle(
                    "Звуки чата и звонков",
                    "В Big Picture громкость зависит от звуков меню.",
                    !p.disable_chat_sounds,
                    A::Ui(Cmd::ChatSounds(self.rt.profile_key)),
                );
            }
            Group::Accounts => {
                b.panel.slots = self.couch_slots().collect();
                for card in self.rt.account_cards() {
                    let Some((busy, connected)) = self.couch_slot(card.slot) else {
                        continue;
                    };
                    let status = format!("{}   ·   {}", card.store.label(), card.status);
                    let (value, edit) = if busy {
                        ("Подключение", Edit::None)
                    } else if !connected {
                        ("Войти в окне", Edit::Desktop(Cmd::Activate(card.slot)))
                    } else if card.selected {
                        ("Активен", Edit::None)
                    } else {
                        ("Выбрать", Edit::Activate(card.slot))
                    };
                    let note = if let Some(amount) = card.balance {
                        format!("{status}   ·   {amount}")
                    } else {
                        status
                    };
                    b.row(card.store.icon(), card.name, note, value, edit);
                    let row = b.panel.rows.last_mut().unwrap();
                    row.avatar = card.avatar;
                    row.account_slot = Some(card.slot);
                }
                for store in [Store::Steam, Store::Epic] {
                    b.row(
                        store.icon(),
                        format!("Добавить аккаунт {}", store.label()),
                        "Вход откроется в обычном окне DASH.",
                        "",
                        Edit::Desktop(Cmd::AddAccount(store)),
                    );
                }
                b.row(
                    "gear",
                    "Все настройки DASH",
                    "Открыть настройки в обычном окне.",
                    "",
                    Edit::Desktop(Cmd::SettingsTab(0)),
                );
            }
        }
        b.sheet.selected = selected.min(b.sheet.choices.len().saturating_sub(1));
        self.rt.couch.sheet = Some(b.finish());
    }

    fn couch_slots(&self) -> impl Iterator<Item = (u64, bool, bool)> + '_ {
        self.rt
            .all_steam()
            .filter(|s| s.id.is_some())
            .map(|s| (s.generation, s.busy, s.session.is_some()))
            .chain(
                self.rt
                    .all_epic()
                    .filter(|s| !s.id.is_empty())
                    .map(|s| (s.generation, s.busy, s.session.is_some())),
            )
    }
    fn couch_slot(&self, slot: u64) -> Option<(bool, bool)> {
        self.couch_slots()
            .find(|row| row.0 == slot)
            .map(|(_, busy, ready)| (busy, ready))
    }

    fn open_couch_options(&mut self, group: Group, menu: bool, parent: usize, pick: Pick) {
        let p = &self.rt.prefs;
        let mut b = Builder::new(self, group, menu);
        b.panel.parent = Some(parent);
        let title = match pick {
            Pick::Language => {
                let scope = language::Scope::global(self.rt.profile_key);
                b.sheet.native = D::Languages(scope);
                for &(code, name) in language::LANGUAGES {
                    b.option(
                        name,
                        "",
                        p.steam_files(None).0 == code,
                        Edit::Apply(Cmd::InstallLanguage(scope, Some(code))),
                    );
                }
                "Язык файлов Steam"
            }
            Pick::Updates => {
                b.sheet.native = D::UpdatePolicy;
                for (mode, note) in [
                    (
                        UpdatePolicy::Manual,
                        "Вы сами выбираете, когда скачивать обновления.",
                    ),
                    (
                        UpdatePolicy::Favorites,
                        "Автоматически обновлять только избранные игры.",
                    ),
                    (
                        UpdatePolicy::All,
                        "Автоматически обновлять все доступные игры.",
                    ),
                ] {
                    b.option(
                        mode.label(),
                        note,
                        p.game_updates == mode,
                        Edit::Apply(Cmd::UpdatePolicy(mode)),
                    );
                }
                "Автообновление игр"
            }
            Pick::Status => {
                use GamePresence::*;
                for (mode, note) in [
                    (Primary, "Только когда игра запущена с основного аккаунта."),
                    (LaunchOwner, "Сообщать о запуске с выбранного аккаунта."),
                    (Hidden, "DASH не будет отправлять статус игры в Steam."),
                ] {
                    b.option(
                        mode.label(),
                        note,
                        p.steam_playing == mode,
                        Edit::Presence(mode),
                    );
                }
                "Статус игры в Steam"
            }
            Pick::ChatCache => {
                b.option(
                    "Оставить копию",
                    "Переписка останется на этом ПК.",
                    false,
                    Edit::Cancel,
                );
                b.option(
                    "Отключить и удалить",
                    "Будет удалена только копия на этом ПК.",
                    false,
                    Edit::Apply(Cmd::ChatCache),
                );
                "Удалить локальную переписку?"
            }
            Pick::Reset => {
                b.option(
                    "Оставить как есть",
                    "Сохранить текущие настройки геймпада.",
                    false,
                    Edit::Cancel,
                );
                b.option(
                    "Сбросить управление",
                    "Автовыбор кнопок, средняя чувствительность и обычный повтор.",
                    false,
                    Edit::Apply(Cmd::Controls(Change::Reset)),
                );
                "Сбросить управление?"
            }
        };
        b.sheet.title = title.into();
        self.popup = b.sheet.native;
        self.rt.couch.sheet = Some(b.finish());
    }

    pub(super) fn sync_couch_settings(&mut self) {
        let Some(s) = self.rt.couch.sheet.as_ref().filter(|s| s.binding.is_some()) else {
            return;
        };
        if s.binding != Some(Binding::new(self)) {
            if s.settings.is_some() && self.popup == s.native {
                self.popup = D::None;
            }
            self.rt.couch.sheet = None;
        } else if let Some(panel) = s.settings.as_ref().filter(|p| {
            self.popup == s.native
                && (p.loading != self.rt.loading
                    || (p.group == Group::Accounts
                        && self.couch_slots().ne(p.slots.iter().copied())))
        }) {
            let (group, index, menu) =
                (panel.group, panel.parent.unwrap_or(s.selected), panel.menu);
            self.popup = D::None;
            self.couch_settings(group, index, menu);
        }
    }

    pub(super) fn close_couch_settings(&mut self) -> bool {
        let Some(panel) = self
            .rt
            .couch
            .sheet
            .as_ref()
            .and_then(|s| s.settings.as_ref())
        else {
            return false;
        };
        let (group, menu, parent) = (panel.group, panel.menu, panel.parent);
        self.popup = D::None;
        self.rt.couch.sheet = None;
        if let Some(index) = parent {
            self.couch_settings(group, index, menu);
        } else if menu {
            self.couch_menu();
            if let Some(s) = self.rt.couch.sheet.as_mut() {
                s.selected = s
                    .choices
                    .iter()
                    .position(|v| matches!(v.2, Order::Settings(_)))
                    .unwrap_or_default();
            }
        }
        true
    }

    pub(super) fn change_couch_setting(
        &mut self,
        sheet: Sheet,
        edit: Edit,
        forward: Option<bool>,
        cx: &mut Cx,
    ) {
        let Some(panel) = sheet.settings.as_deref() else {
            return;
        };
        let (group, menu) = (panel.group, panel.menu);
        let index = panel.parent.unwrap_or(sheet.selected);
        if self.rt.loading
            || panel.loading
            || sheet.binding != Some(Binding::new(self))
            || sheet.native != self.popup
        {
            self.rt.couch.sheet = Some(sheet);
            self.sync_couch_settings();
            return;
        }
        let action = match edit {
            Edit::Step(prev, next) => A::Ui(if forward == Some(false) { prev } else { next }),
            Edit::Toggle(action, on) if forward != Some(on) => action,
            Edit::Pick(pick) if forward.is_none() => {
                self.open_couch_options(group, menu, index, pick);
                return;
            }
            Edit::Apply(cmd) if forward.is_none() && panel.nested() => {
                if matches!(cmd, Cmd::ChatCache) && self.rt.prefs.disable_chat_cache {
                    self.couch_settings(group, index, menu);
                    return;
                }
                A::Ui(cmd)
            }
            Edit::Presence(mode) if forward.is_none() && panel.nested() => {
                self.rt.prefs.steam_playing = mode;
                self.save();
                self.couch_settings(group, index, menu);
                return;
            }
            Edit::Cancel if forward.is_none() => {
                self.couch_settings(group, index, menu);
                return;
            }
            Edit::Desktop(cmd) if forward.is_none() => {
                if let Cmd::Activate(slot) = cmd {
                    if self.couch_slot(slot) != Some((false, false)) {
                        self.couch_settings(group, index, menu);
                        return;
                    }
                }
                self.toggle_couch(cx);
                self.act(A::Ui(cmd), cx);
                return;
            }
            Edit::Activate(slot) if forward.is_none() => {
                if self.couch_slot(slot) != Some((false, true))
                    || !self
                        .rt
                        .account_cards()
                        .iter()
                        .any(|c| c.slot == slot && !c.selected)
                {
                    self.couch_settings(group, index, menu);
                    return;
                }
                self.activate_couch_account(slot, cx);
                return;
            }
            _ => {
                self.rt.couch.sheet = Some(sheet);
                return;
            }
        };
        let previous_level = self.rt.prefs.couch_volume();
        self.act(action, cx);
        if matches!(action, A::Ui(Cmd::CouchVolume(_)))
            && self.rt.prefs.couch_volume() == previous_level
        {
            // A held direction at the limit must not create another sheet
            // (which would register as a fresh navigation sound).
            self.rt.couch.sheet = Some(sheet);
            return;
        }
        if self.rt.couch.active
            && self.popup == D::None
            && sheet.binding == Some(Binding::new(self))
        {
            self.couch_settings(group, index, menu);
        }
    }

    // Navigation can repeat, but every value change must refer to a real painted
    // row. In particular a held direction cannot accept a confirmation dialog.
    fn adjust_couch_setting(&mut self, id: u64, index: usize, forward: bool, cx: &mut Cx) {
        let Some(mut sheet) = self.rt.couch.sheet.take_if(|s| {
            s.id == id
                && s.visible(index)
                && s.settings.is_some()
                && matches!(
                    s.choices[index].2,
                    Order::Preference(Edit::Step(..) | Edit::Toggle(..))
                )
        }) else {
            return;
        };
        sheet.selected = index;
        let Order::Preference(cmd) = sheet.choices[index].2 else {
            unreachable!()
        };
        self.change_couch_setting(sheet, cmd, Some(forward), cx);
    }

    pub(crate) fn couch_setting_click(&mut self, id: u64, press: Press, cx: &mut Cx) {
        if !self.rt.couch.active || !self.check_couch_product() {
            return;
        }
        self.couch_sync_popup();
        let Some(sheet) = self
            .rt
            .couch
            .sheet
            .as_ref()
            .filter(|s| s.id == id && s.visible(s.selected))
        else {
            cx.notify();
            return;
        };
        let Some(panel) = sheet.settings.as_ref() else {
            return;
        };
        self.rt.updater.activity();
        match press {
            Press::Section(group) => {
                let menu = panel.menu;
                self.popup = D::None;
                self.couch_settings(group, 0, menu);
            }
            Press::Step(index, forward) => self.adjust_couch_setting(id, index, forward, cx),
        }
        cx.notify();
    }

    pub(super) fn couch_settings_input(&mut self, button: Pad, cx: &mut Cx) -> bool {
        let Some(s) = self.rt.couch.sheet.as_mut() else {
            return false;
        };
        let Some(panel) = s.settings.as_ref() else {
            return false;
        };
        match button {
            Pad::LB | Pad::RB => {
                let (group, menu) = (panel.group.step(button == Pad::RB), panel.menu);
                self.popup = D::None;
                self.couch_settings(group, 0, menu);
            }
            Pad::Left | Pad::Right => {
                let (id, at) = (s.id, s.selected);
                self.adjust_couch_setting(id, at, button == Pad::Right, cx);
            }
            Pad::LT => s.selected = s.selected.saturating_sub(5),
            Pad::RT => s.selected = (s.selected + 5).min(s.choices.len().saturating_sub(1)),
            Pad::Start => {
                self.popup = D::None;
                self.rt.couch.sheet = None;
            }
            _ => return false,
        }
        true
    }
}

#[cfg(feature = "previews")]
impl Launcher {
    pub(crate) fn preview_couch_settings(&mut self, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        self.toggle_couch(cx);
        let (group, index) = match self.snapshot.as_deref() {
            Some("console-schedule") => {
                self.rt.prefs.schedule.enabled = true;
                (Group::Schedule, 1)
            }
            Some("console-chats") => (Group::Chats, 1),
            Some("console-identities") => {
                self.sample_players(self.index("arc"), true, cx);
                (Group::Accounts, 1)
            }
            Some("console-languages") => {
                self.open_couch_options(Group::Downloads, true, 3, Pick::Language);
                return;
            }
            Some("console-settings" | "compact-console-settings") => {
                self.rt.prefs.download_mbps = 25;
                (Group::Downloads, 0)
            }
            _ => {
                self.rt.prefs.controls.symbols = Symbols::PlayStation;
                (Group::Pad, 0)
            }
        };
        self.couch_settings(group, index, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn paint(a: &Launcher) -> u64 {
        let s = a.rt.couch.sheet.as_ref().unwrap();
        s.simulate_paint();
        s.id
    }

    fn key(a: &mut Launcher, button: Pad, cx: &mut Cx) {
        paint(a);
        a.couch_input(button, cx);
    }

    #[gpui::test]
    fn menu_focus_and_controller_values_survive_section_changes(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            let page = a.page;
            a.begin_couch(cx);
            let position = a.rt.couch.index();
            a.couch_input(Pad::Start, cx);
            if matches!(a.rt.couch.focused(), Some(Entry::Game(..))) {
                let menu = a.rt.couch.sheet.as_ref().unwrap();
                let main = menu
                    .choices
                    .iter()
                    .position(|v| matches!(v.2, Order::MainMenu))
                    .unwrap();
                a.couch_sheet_pick(paint(a), Some(main), cx);
            }
            let menu = a.rt.couch.sheet.as_ref().unwrap();
            let at = menu
                .choices
                .iter()
                .position(|v| matches!(v.2, Order::Settings(_)))
                .unwrap();
            a.couch_sheet_pick(paint(a), Some(at), cx);
            a.couch_input(Pad::Right, cx);
            assert_eq!(a.rt.prefs.controls.symbols, Symbols::Auto);
            let old = paint(a);
            a.couch_input(Pad::Left, cx);
            assert_eq!(a.rt.prefs.controls.symbols, Symbols::PlayStation);
            a.couch_setting_click(old, Press::Step(0, true), cx);
            assert_eq!(a.rt.prefs.controls.symbols, Symbols::PlayStation);
            key(a, Pad::Down, cx);
            key(a, Pad::Right, cx);
            assert_eq!(a.rt.prefs.controls.sensitivity, High);
            key(a, Pad::RB, cx);
            let motion = a.motion;
            key(a, Pad::A, cx);
            assert_ne!(a.motion, motion);
            key(a, Pad::B, cx);
            assert_eq!(a.rt.couch.sheet.as_ref().unwrap().selected, at);
            key(a, Pad::B, cx);
            assert!(a.rt.couch.sheet.is_none() && a.rt.couch.active && a.page == page);
            assert_eq!(position, a.rt.couch.index());
            a.toggle_couch(cx);
            assert_eq!(a.rt.prefs.controls.symbols, Symbols::PlayStation);
        });
    }

    #[gpui::test]
    fn menu_volume_mutes_and_restores_from_controller_and_pointer(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.begin_couch(cx);
            a.couch_settings(Group::Pad, 0, true);
            let at =
                a.rt.couch
                    .sheet
                    .as_ref()
                    .unwrap()
                    .choices
                    .iter()
                    .position(|row| {
                        matches!(
                            row.2,
                            Order::Preference(Edit::Step(
                                Cmd::CouchVolume(false),
                                Cmd::CouchVolume(true)
                            ))
                        )
                    })
                    .unwrap();
            for _ in 0..at {
                key(a, Pad::Down, cx);
            }
            for _ in 0..4 {
                key(a, Pad::Left, cx);
            }
            let muted_id = paint(a);
            a.couch_input(Pad::Left, cx);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert_eq!(sheet.id, muted_id);
            assert_eq!(sheet.selected, at);
            assert_eq!(sheet.settings.as_ref().unwrap().rows[at].value, "Выкл.");
            assert_eq!(a.rt.prefs.couch_volume(), 0);
            a.couch_setting_click(paint(a), Press::Step(at, true), cx);
            assert_eq!(a.rt.prefs.couch_volume(), 10);
            key(a, Pad::Right, cx);
            assert_eq!(a.rt.prefs.couch_volume(), 20);
        });
    }

    #[gpui::test]
    fn epic_only_bit_display_keeps_the_download_limit_and_skips_steam_language(
        cx: &mut TestAppContext,
    ) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.begin_couch(cx);
            a.rt.prefs.download_mbps = 10;
            a.region = crate::library::Region::for_store(Store::Epic);
            a.couch_settings(Group::Downloads, 0, false);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert!(!sheet
                .choices
                .iter()
                .any(|row| matches!(row.2, Order::Preference(Edit::Pick(Pick::Language)))));
            let toggle = sheet
                .choices
                .iter()
                .position(|row| {
                    matches!(
                        row.2,
                        Order::Preference(Edit::Toggle(A::Ui(Cmd::NetworkBits), false))
                    )
                })
                .unwrap();
            a.couch_sheet_pick(paint(a), Some(toggle), cx);
            assert_eq!(a.rt.prefs.download_mbps, 10);
            assert!(a.rt.prefs.network_bits);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert_eq!(sheet.settings.as_ref().unwrap().rows[0].value, "80 Мбит/с");
        });
    }

    #[gpui::test]
    fn download_switch_allows_play_and_retains_manual_resume_hint(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.begin_couch(cx);
            a.rt.prefs.pause_while_playing = true;
            a.couch_settings(Group::Downloads, 1, false);
            let sheet = a.rt.couch.sheet.as_ref().unwrap();
            assert!(matches!(
                sheet.choices[1].2,
                Order::Preference(Edit::Toggle(A::Ui(Cmd::PauseWhilePlaying), false))
            ));
            assert!(sheet.settings.as_ref().unwrap().rows[1]
                .note
                .contains("Продолжить"));
            key(a, Pad::Right, cx);
            assert!(!a.rt.prefs.pause_while_playing);
            key(a, Pad::Left, cx);
            assert!(a.rt.prefs.pause_while_playing);
        });
    }

    #[gpui::test]
    fn interrupted_settings_cannot_apply_to_a_different_profile(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.begin_couch(cx);
            a.rt.loading = true;
            a.couch_settings(Group::Downloads, 0, false);
            key(a, Pad::Left, cx);
            assert_eq!(a.rt.prefs.download_mbps, 0);
            let stale = paint(a);
            a.rt.loading = false;
            a.couch_setting_click(stale, Press::Step(0, true), cx);
            assert_eq!(a.rt.prefs.download_mbps, 0);
            key(a, Pad::Left, cx);
            assert_eq!(a.rt.prefs.download_mbps, 100);
            key(a, Pad::Right, cx);
            assert_eq!(a.rt.prefs.download_mbps, 0);
            let stale = paint(a);
            a.rt.session += 1;
            a.couch_sheet_pick(stale, Some(0), cx);
            assert!(a.rt.couch.sheet.is_none() && a.rt.prefs.download_mbps == 0);
            a.couch_settings(Group::Schedule, 1, false);
            let original = a.rt.prefs.schedule.bounds();
            key(a, Pad::Right, cx);
            assert_ne!(a.rt.prefs.schedule.bounds(), original);
            key(a, Pad::Left, cx);
            assert_eq!(a.rt.prefs.schedule.bounds(), original);
            a.couch_settings(Group::Overlay, 1, false);
            let old = a.rt.prefs.overlay_shortcut;
            key(a, Pad::Left, cx);
            assert_eq!(a.rt.prefs.overlay_shortcut.next(), old);
        });
    }

    #[gpui::test]
    fn language_and_policy_use_native_context_and_confirm_before_writes(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.begin_couch(cx);
            a.couch_settings(Group::Downloads, 3, false);
            key(a, Pad::A, cx);
            assert!(matches!(a.popup, D::Languages(_)));
            let before = a.rt.prefs.steam_files(None);
            let at = usize::from(before.0 == "russian");
            a.couch_sheet_pick(paint(a), Some(at), cx);
            assert_eq!(a.rt.prefs.steam_files(None), language::LANGUAGES[at]);
            assert!(a.popup == D::None && a.rt.couch.sheet.as_ref().unwrap().selected == 3);
            a.couch_sheet_pick(paint(a), Some(5), cx);
            assert!(a.popup == D::UpdatePolicy);
            key(a, Pad::Down, cx);
            assert_eq!(a.rt.prefs.game_updates, UpdatePolicy::Manual);
            key(a, Pad::A, cx);
            assert_eq!(a.rt.prefs.game_updates, UpdatePolicy::Favorites);
            key(a, Pad::A, cx);
            a.toggle_couch(cx);
            assert!(a.popup == D::None);
            a.begin_couch(cx);
            a.couch_settings(Group::Chats, 3, false);
            key(a, Pad::A, cx);
            key(a, Pad::Right, cx);
            key(a, Pad::A, cx);
            assert!(!a.rt.prefs.disable_chat_cache);
            key(a, Pad::A, cx);
            key(a, Pad::Down, cx);
            key(a, Pad::A, cx);
            assert!(a.rt.prefs.disable_chat_cache);
        });
    }

    #[gpui::test]
    fn chat_alerts_keep_preview_private_and_overlay_independent(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.region = crate::library::Region::for_store(Store::Epic);
            a.rt.prefs = serde_json::from_str(r#"{"overlay_messages":true}"#).unwrap();
            a.begin_couch(cx);
            a.couch_settings(Group::Chats, 0, true);
            assert!(!a.rt.prefs.disable_chat_alerts && !a.rt.prefs.chat_alert_preview);
            key(a, Pad::Down, cx);
            key(a, Pad::Right, cx);
            assert!(a.rt.prefs.chat_alert_preview);
            let saved = serde_json::to_string(&a.rt.prefs).unwrap();
            let restored: crate::library::Prefs = serde_json::from_str(&saved).unwrap();
            assert!(restored.chat_alert_preview && !restored.disable_chat_alerts);

            key(a, Pad::Up, cx);
            key(a, Pad::Left, cx);
            assert!(a.rt.prefs.disable_chat_alerts && !a.rt.prefs.chat_alert_preview);
            key(a, Pad::Down, cx);
            key(a, Pad::A, cx);
            let profile = a.rt.profile_key;
            a.command(
                Cmd::ChatAlertPreview {
                    profile,
                    show: true,
                },
                cx,
            );
            assert!(!a.rt.prefs.chat_alert_preview);
            a.command(Cmd::ChatAlerts(profile), cx);
            assert!(!a.rt.prefs.disable_chat_alerts && !a.rt.prefs.chat_alert_preview);
            a.command(
                Cmd::ChatAlertPreview {
                    profile: profile ^ 1,
                    show: true,
                },
                cx,
            );
            assert!(!a.rt.prefs.chat_alert_preview);
            assert!(a.rt.prefs.overlay_messages);
        });
    }

    #[gpui::test]
    fn chat_sound_switch_is_persistent_and_scoped_to_the_current_profile(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.begin_couch(cx);
            a.couch_settings(Group::Chats, 0, true);
            let at =
                a.rt.couch
                    .sheet
                    .as_ref()
                    .unwrap()
                    .choices
                    .iter()
                    .position(|row| {
                        matches!(
                            row.2,
                            Order::Preference(Edit::Toggle(A::Ui(Cmd::ChatSounds(_)), _))
                        )
                    })
                    .unwrap();
            a.couch_settings(Group::Chats, at, true);
            assert!(!a.rt.prefs.disable_chat_sounds);
            key(a, Pad::Left, cx);
            let json = serde_json::to_string(&a.rt.prefs).unwrap();
            let restored: crate::library::Prefs = serde_json::from_str(&json).unwrap();
            assert!(restored.disable_chat_sounds && !restored.disable_chat_alerts);
            a.command(Cmd::ChatSounds(a.rt.profile_key ^ 1), cx);
            assert!(a.rt.prefs.disable_chat_sounds);
            a.command(Cmd::ChatSounds(a.rt.profile_key), cx);
            assert!(!a.rt.prefs.disable_chat_sounds);
        });
    }

    #[gpui::test]
    fn epic_chat_autoload_is_shared_with_desktop_and_only_listed_for_epic(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            let row = |a: &Launcher| {
                a.rt.couch
                    .sheet
                    .as_ref()
                    .unwrap()
                    .choices
                    .iter()
                    .position(|choice| {
                        matches!(
                            choice.2,
                            Order::Preference(Edit::Toggle(A::Ui(Cmd::EpicChatAutoload { .. }), _))
                        )
                    })
            };
            a.region = crate::library::Region::for_store(Store::Steam);
            a.begin_couch(cx);
            a.couch_settings(Group::Chats, 0, false);
            assert!(row(a).is_none());
            a.region = crate::library::Region::for_store(Store::Epic);
            a.couch_settings(Group::Chats, 0, false);
            a.couch_settings(Group::Chats, row(a).unwrap(), false);
            key(a, Pad::Left, cx);
            assert!(!a.rt.prefs.epic_chat_autoload());
            key(a, Pad::Right, cx);
            assert!(a.rt.prefs.epic_chat_autoload());
            assert!(!a.rt.prefs.disable_chat_preload && !a.rt.prefs.chat_alert_preview);
        });
    }

    #[gpui::test]
    fn incoming_calls_toggle_is_shared_with_desktop_and_only_listed_for_steam(
        cx: &mut TestAppContext,
    ) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.region = crate::library::Region::for_store(Store::Steam);
            a.begin_couch(cx);
            a.couch_settings(Group::Chats, 5, false);
            assert!(!a.rt.prefs.hide_incoming_calls);
            key(a, Pad::A, cx);
            assert!(a.rt.prefs.hide_incoming_calls);
            key(a, Pad::Right, cx);
            assert!(!a.rt.prefs.hide_incoming_calls);
            a.region = crate::library::Region::for_store(Store::Epic);
            a.couch_settings(Group::Chats, 0, false);
            assert!(!a
                .rt
                .couch
                .sheet
                .as_ref()
                .unwrap()
                .choices
                .iter()
                .any(|row| {
                    matches!(
                        row.2,
                        Order::Preference(Edit::Toggle(A::Ui(Cmd::ChatIncoming), _))
                    )
                }));
        });
    }

    #[gpui::test]
    fn disconnect_between_frames_cannot_change_account_or_open_login(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.sample_players(a.index("arc"), true, cx);
            let active = a.rt.steam.id;
            a.begin_couch(cx);
            a.couch_settings(Group::Accounts, 1, false);
            let id = paint(a);
            a.rt.accounts.steam[0].session = None;
            a.couch_sheet_pick(id, Some(1), cx);
            assert!(a.rt.couch.active && a.rt.steam.id == active && !a.rt.login.active());
            let next = a.rt.couch.sheet.as_ref().unwrap();
            assert_ne!(next.id, id);
            assert!(matches!(
                next.choices[1].2,
                Order::Preference(Edit::Desktop(_))
            ));
        });
    }
}
