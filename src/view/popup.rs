mod artwork;
mod components;
mod launch;
use super::pages::money;
use super::*;

const W: f32 = 498.;
const INNER: f32 = W - 56.;

fn primary(y: f32, title: &str, a: A, cx: &mut Cx) -> Button {
    primary_keyed("accept", y, title, a, cx)
}
fn primary_keyed(id: impl Into<SharedString>, y: f32, title: &str, a: A, cx: &mut Cx) -> Button {
    click(
        id,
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
                    .child(rect(12., 10., 70., 105.).child(if g.owned {
                        library_poster(g, 70., 105., 7.)
                    } else {
                        poster(g, 70., 105., 7.)
                    }))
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

    fn claim_content(&self, mut d: Div, ticket: u64, cx: &mut Cx) -> Div {
        use crate::free_license::{Action, Stage};
        let s = &self.rt.claim;
        let command = |a| A::Ui(Cmd::FreeLicense(a));
        d = d
            .child(label(28., 88., INNER, s.title.clone(), 19., BOLD, WHITE))
            .child(glyph(28., 116., "steam", 17., SOFT))
            .child(label(
                53.,
                116.,
                INNER - 25.,
                s.price_caption(),
                14.,
                MED,
                SOFT,
            ));
        let mut row = rect(28., 146., INNER, 72.)
            .rounded(px(13.))
            .bg(rgb(0x323232));
        if let Some(owner) = s.owner() {
            if let Some(card) = self
                .rt
                .account_cards()
                .into_iter()
                .find(|c| c.store == Store::Steam && c.slot == owner.slot)
            {
                row =
                    row.child(rect(13., 13., 46., 46.).child(super::players::portrait(&card, 46.)));
            } else {
                row = row.child(glyph(24., 36., "steam", 24., WHITE));
            }
            let select = s.seats.len() > 1 && s.stage == Stage::Ready;
            let name_w = INNER - if select { 173. } else { 90. };
            row = row
                .child(label(
                    73.,
                    25.,
                    name_w,
                    owner.name.clone(),
                    16.,
                    BOLD,
                    WHITE,
                ))
                .child(label(
                    73.,
                    48.,
                    name_w,
                    format!("Steam ID  ·  {}", owner.steam),
                    13.,
                    REG,
                    SOFT,
                ));
            if select {
                row = row
                    .child(round(
                        "claim-prev",
                        INNER - 91.,
                        19.,
                        34.,
                        "left",
                        command(Action::Next(ticket, false)),
                        cx,
                    ))
                    .child(round(
                        "claim-next",
                        INNER - 47.,
                        19.,
                        34.,
                        "right",
                        command(Action::Next(ticket, true)),
                        cx,
                    ));
            }
        } else {
            row = row.child(glyph(20., 36., "steam", 24., WHITE)).child(label(
                58.,
                36.,
                INNER - 70.,
                if s.stage == Stage::AlreadyOwned {
                    "В библиотеке Steam"
                } else {
                    "Нужен аккаунт Steam"
                },
                16.,
                MED,
                WHITE,
            ));
        }
        let (text, action) = match s.stage {
            Stage::Ready => ("Добавить в библиотеку", command(Action::Confirm(ticket))),
            Stage::NeedsLogin => ("Выбрать аккаунт", A::Show(D::Players)),
            Stage::Checking => ("Отменить", A::Dismiss),
            Stage::Complete | Stage::AlreadyOwned => ("Готово", A::Dismiss),
            _ => ("Закрыть", A::Dismiss),
        };
        let website = matches!(
            s.stage,
            Stage::Ready | Stage::NeedsLogin | Stage::Awaiting | Stage::Problem(_)
        );
        d = d
            .child(row)
            .child(
                rect(28., 234., INNER, 42.).child(super::product_page::paragraph(
                    s.stage.status(),
                    INNER,
                    15.,
                    21.,
                    2,
                    SOFT,
                )),
            )
            .child(primary_keyed(
                format!("claim-accept-{ticket}"),
                if website { 280. } else { 315. },
                text,
                action,
                cx,
            ));
        if website {
            d = d.child(
                click(
                    format!("claim-site-{ticket}"),
                    rect(28., 333., INNER, 38.)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(font("Открыть страницу в Steam", 14., MED, SOFT)),
                    command(Action::Website(ticket)),
                    cx,
                )
                .hover(|el| el.bg(rgba(0xffffff0b)).rounded(px(10.))),
            );
        }
        d
    }

    pub(crate) fn source_choice_scope(
        &self,
        i: usize,
        n: usize,
    ) -> Option<crate::install::play::Scope> {
        let game = self.games.get(i)?;
        if matches!(game.sources.get(n)?.target, Target::File(_)) && !Self::independent_file(game, n) {
            return None;
        }
        self.play_scope(i, n)
    }

    fn source_choices(&self, i: usize) -> Vec<(Store, crate::install::play::Scope)> {
        let mut choices = Vec::new();
        let Some(game) = self.games.get(i) else {
            return choices;
        };
        for store in [Store::Steam, Store::Epic] {
            if let Some(scope) = game
                .sources
                .iter()
                .enumerate()
                .filter(|(_, s)| s.target.store() == store)
                .find_map(|(n, _)| self.source_choice_scope(i, n))
            {
                choices.push((store, scope));
            }
        }
        for (n, source) in game.sources.iter().enumerate() {
            if !matches!(source.target, Target::File(_)) {
                continue;
            }
            if let Some(scope) = self.source_choice_scope(i, n) {
                choices.push((Store::Local, scope));
            }
        }
        choices
    }

    pub fn popup_view(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let mut management = Vec::new();
        let mut folders = Vec::new();
        let mut versions = Vec::new();
        let mut destinations = std::collections::BTreeMap::new();
        let removal = match self.popup {
            D::Remove(i, key) => Some(self.removal_prompt(i, key)),
            _ => None,
        };
        let cancel = self.cancel_prompt();
        let (title, height) = match self.popup {
            D::Choose(i, _) => {
                versions = self.source_choices(i);
                let rows = versions.len() as f32 * 58.;
                ("Выберите источник", 166. + rows.min((h - 230.).max(58.)))
            }

            D::SteamMini => return self.community_profile_popup(w, h, cx),
            D::Artwork => return self.artwork_popup(w, h, cx),
            D::Cart => return self.cart_popup(w, h, cx),
            D::Settings => ("Настройки", 467.),
            D::Players | D::SignOut(_) | D::Owners(_) | D::Balances => {
                return self.player_picker(w, h, cx)
            }
            D::Account => return self.account_menu(w, h, cx),
            D::Context(i) => return self.context_menu(i, w, h, cx),
            D::Filters => ("Фильтры библиотеки", 409.),
            D::Hidden => ("Скрытые игры", (h - 64.).min(520.)),
            D::Remove(..) => {
                let checked = removal.as_ref().is_some_and(|p| p.checked.is_some());
                ("Удаление игры", if checked { 350. } else { 294. })
            }
            D::Profile => ("Мой профиль", 411.),
            D::Add => ("Добавить игру", if self.demo { 436. } else { 492. }),
            D::Social(view) => return self.social_popup(view, w, h, cx),
            D::Friend(i) => {
                let Some(person) = self.rt.contacts.get(i) else {
                    return div();
                };
                if person.store == Store::Epic {
                    return self.epic_friend_popup(i, w, h, cx);
                }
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
                let actions = if self.current_friend(person.store, person.id).is_some() {
                    56.
                } else {
                    0.
                };
                ("Профиль друга", 325. + extra + actions)
            }
            D::Manage(i) => {
                if self.games.get(i).is_none() {
                    return div();
                }
                management = self.manage_rows(i);
                let rows = (management.len() as f32 * 52.).min((h - 162.).max(52.));
                ("Управление игрой", 130. + rows)
            }
            D::GameFolders(i) => {
                folders = self.game_folders(i);
                (
                    "Открыть папку",
                    130. + folders.len().clamp(1, 5) as f32 * 65.,
                )
            }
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
            D::LaunchOptions(_) => ("Параметры запуска", 456.),

            D::Albums(i) => return self.albums(i, w, h, cx),
            D::FolderContents(n) => return self.folder_contents(n, w, h, cx),
            D::NewShelf => return self.create_shelf(w, h, cx),
            D::Trophy(i, n) => return self.trophy_view(i, n, w, h, cx),
            D::Connect(_) => ("Подключите аккаунт", 228.),
            D::Notice => ("Сообщение", 228.),
            D::SteamSetup => ("Модуль Steam", 228.),
            D::UpdatePolicy => ("Автообновление игр", 388.),
            D::Languages(scope) => {
                let base = if scope.game.is_some() { 242. } else { 189. };
                let rows = (((h - 64.).min(594.) - base) / 48.).floor().max(3.);
                ("Язык файлов Steam", base + rows * 48.)
            }
            D::FreeLicense(_) => ("Получить в Steam", 389.),
            D::Components(i) => (
                if self.install_plan(i).is_some_and(|plan| plan.change) {
                    "Компоненты игры"
                } else {
                    "Состав установки"
                },
                self.components_height(i, h),
            ),
            D::Prices(_) => ("Выберите магазин", 341.),
            D::CancelDownload => (cancel.title, 268.),
            D::InstallDisk(i) => {
                let Some(game) = self.games.get(i) else {
                    return div();
                };
                // Use the same drive snapshot for sizing and drawing. The
                // command rechecks the chosen folder before starting work.
                destinations = self.destinations(i);
                let rows = destinations.len().max(1) as f32;
                (
                    if game.installed() {
                        "Куда перенести игру?"
                    } else {
                        "Куда установить игру?"
                    },
                    198. + (rows * 76.).min((h - 270.).max(76.)),
                )
            }
            D::Sources(i) => {
                let base = if self.language_scope(i).is_some() {
                    344.
                } else {
                    292.
                };
                (
                    "Свойства игры",
                    base + (self.games[i].sources.len() as f32 * 52.)
                        .min((h - base - 68.).clamp(52., 312.)),
                )
            }
            D::None => return div(),
        };
        let scrim = click(
            "scrim",
            rect(0., 0., w, h).bg(rgba(0x000000a6)).occlude(),
            A::Dismiss,
            cx,
        )
        .cursor_default();
        let artwork_game = self.artwork_properties_game();
        let artwork_width = 134.;
        let artwork_x = W - 60. - 8. - artwork_width;
        let title_width = if artwork_game.is_some() {
            artwork_x - 28. - 8.
        } else if matches!(self.popup, D::Friend(_)) {
            INNER - 128.
        } else {
            INNER - 40.
        };
        let mut d = panel((w - W) / 2., (h - height) / 2., W, height, 21.)
            .occlude()
            .bg(rgb(0x242424))
            .border_color(rgb(0x414141))
            .child(label(28., 39., title_width, title, 24., BOLD, WHITE))
            .child(round("cancel", W - 60., 20., 34., "x", A::Dismiss, cx));
        if let Some(i) = artwork_game {
            let pill = rect(artwork_x, 20., artwork_width, 34.)
                .rounded_full()
                .bg(rgba(0xffffff1c))
                .border_1()
                .border_color(rgba(0xffffff23))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .child(icon("camera", 16., WHITE))
                .child(font("Оформление", 14., MED, WHITE));
            d = d.child(
                click(
                    format!("game-artwork-{i}"),
                    pill,
                    A::Artwork(crate::artwork::Edit::Open(i)),
                    cx,
                )
                .hover(|el| el.bg(rgba(0xffffff38))),
            );
        }
        d = match self.popup {
            D::LaunchOptions(scope) => self.play_panel(d, scope, cx),
            D::Languages(scope) => {
                use crate::install::language::LANGUAGES;
                let prefs = &self.rt.prefs;
                let app = scope.game.map(|(_, id)| id);
                let use_default = app.is_some_and(|id| !prefs.steam_files_custom(id));
                let (code, name) = self.scope_language(scope);
                let context = scope
                    .game
                    .and_then(|(i, _)| self.games.get(i))
                    .map_or("Вся библиотека", |g| g.title.as_str());
                d = d
                    .child(label(
                        28.,
                        79.,
                        INNER - 120.,
                        format!("{context}  ·  {name}"),
                        15.,
                        REG,
                        SOFT,
                    ))
                    .child(
                        label(
                            28. + INNER - 116.,
                            79.,
                            95.,
                            format!("Языков · {}", LANGUAGES.len()),
                            14.,
                            MED,
                            MUTED,
                        )
                        .text_align(TextAlign::Right),
                    )
                    .child(glyph(28. + INNER - 17., 79., "down", 15., MUTED));
                let list_top = if app.is_some() {
                    let mut row = rect(28., 104., INNER, 43.)
                        .rounded(px(11.))
                        .bg(rgb(if use_default { 0x414141 } else { 0x303030 }))
                        .child(label(
                            14.,
                            21.,
                            INNER - 62.,
                            self.scope_language_label(scope),
                            15.,
                            MED,
                            WHITE,
                        ));
                    if use_default {
                        row = row.child(glyph(INNER - 34., 21., "check", 17., WHITE));
                    }
                    d = d.child(
                        click(
                            "default-game-language",
                            row,
                            A::Ui(Cmd::InstallLanguage(scope, None)),
                            cx,
                        )
                        .hover(|e| e.bg(rgb(0x484848))),
                    );
                    157.
                } else {
                    104.
                };
                let mut list = div()
                    .id("steam-file-languages")
                    .absolute()
                    .top(px(list_top))
                    .left(px(28.))
                    .w(px(INNER))
                    .h(px(height - list_top - 85.))
                    .overflow_y_scroll();
                let cell = (INNER - 10.) / 2.;
                for pair in LANGUAGES.chunks(2) {
                    let mut line = div().relative().w(px(INNER)).h(px(48.));
                    for (n, &(id, title)) in pair.iter().enumerate() {
                        let chosen = code == id && !use_default;
                        let mut row = rect(n as f32 * (cell + 10.), 0., cell, 41.)
                            .rounded(px(10.))
                            .bg(rgb(if chosen { 0xececec } else { 0x303030 }))
                            .child(label(
                                14.,
                                20.,
                                cell - if chosen { 46. } else { 22. },
                                title,
                                15.,
                                MED,
                                if chosen { BG } else { WHITE },
                            ));
                        if chosen {
                            row = row.child(glyph(cell - 29., 21., "check", 16., BG));
                        }
                        line = line.child(
                            click(
                                format!("steam-file-{id}"),
                                row,
                                A::Ui(Cmd::InstallLanguage(scope, Some(id))),
                                cx,
                            )
                            .hover(move |e| e.bg(rgb(if chosen { WHITE } else { 0x444444 }))),
                        );
                    }
                    list = list.child(line);
                }
                d.child(list)
                    .child(line(
                        height - 54.,
                        "Применится при установке, обновлении или проверке.",
                    ))
                    .child(line(
                        height - 31.,
                        "Если перевода нет, DASH поищет английские файлы.",
                    ))
            }
            D::UpdatePolicy => {
                use crate::install::UpdatePolicy::*;
                for (n, (mode, desc)) in [
                    (Manual, "Только после нажатия «Обновить»"),
                    (Favorites, "Только игры, отмеченные сердцем"),
                    (All, "Все подходящие игры Steam и Epic Games"),
                ]
                .into_iter()
                .enumerate()
                {
                    let chosen = self.rt.prefs.game_updates == mode;
                    let mut row = rect(28., 78. + n as f32 * 76., INNER, 68.)
                        .rounded(px(12.))
                        .bg(rgb(if chosen { 0x393939 } else { 0x2d2d2d }))
                        .child(label(16., 21., INNER - 62., mode.label(), 16., BOLD, WHITE))
                        .child(label(16., 46., INNER - 42., desc, 14., REG, SOFT));
                    if chosen {
                        row = row.child(glyph(INNER - 37., 34., "check", 19., WHITE));
                    }
                    d = d.child(
                        click(
                            format!("update-mode-{n}"),
                            row,
                            A::Ui(Cmd::UpdatePolicy(mode)),
                            cx,
                        )
                        .hover(|e| e.bg(rgb(0x424242))),
                    );
                }
                d.child(line(
                    326.,
                    "DASH учитывает расписание и обновляет только игры",
                ))
                .child(line(350., "с проверенными файлами и известным владельцем."))
            }
            D::CancelDownload => {
                let d = d
                    .child(line(86., cancel.game.to_owned()))
                    .child(line(121., cancel.help[0]))
                    .child(line(146., cancel.help[1]));
                let Some(confirm) = cancel.confirm else {
                    return rect(0., 0., w, h)
                        .child(scrim)
                        .child(d.child(primary(183., cancel.back, A::Dismiss, cx)));
                };
                d
                    .child(btn(
                        "keep-download",
                        28.,
                        183.,
                        INNER * 0.48,
                        49.,
                        cancel.back,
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
                        confirm,
                        "x",
                        A::Ui(Cmd::ConfirmCancel),
                        cx,
                    ))
            }
            D::Components(i) => self.components_panel(d, i, height, cx),
            D::InstallDisk(_) if destinations.is_empty() => d
                .child(line(90., "Нет доступных папок на дисках."))
                .child(line(120., "Проверьте папки в настройках загрузок."))
                .child(primary(height - 76., "Закрыть", A::Dismiss, cx)),
            D::InstallDisk(i) => {
                let key = self.menu_key(i);
                let mut list = div()
                    .id("dash-folders")
                    .absolute()
                    .top(px(110.))
                    .left(px(28.))
                    .w(px(INNER))
                    .h(px(height - 198.))
                    .overflow_y_scroll();
                for (&disk, (path, free)) in &destinations {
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
                                format!("Свободно {}", crate::library::downloads::bytes(*free)),
                                14.,
                                MED,
                                SOFT,
                            )
                            .text_align(TextAlign::Right),
                        )
                        .child(glyph(INNER - 30., 34., "right", 16., SOFT));
                    list = list.child(
                        click(
                            format!("dash-drive-{key}-{disk}-{}", path.display()),
                            row,
                            A::Ui(Cmd::InstallDisk(i, disk)),
                            cx,
                        )
                        .hover(|s| s.bg(rgb(0x414141))),
                    );
                }
                d.child(line(82., self.games[i].title.clone()))
                    .child(list)
                    .child(line(height - 59., "Папки DASH"))
                    .child(line(
                        height - 34.,
                        if self.games[i].installed() {
                            "Сохранения и моды останутся в прежней папке."
                        } else {
                            "Выберите диск для установки игры."
                        },
                    ))
            }
            D::Choose(..) if versions.is_empty() => {
                d.child(line(85., "Библиотека изменилась. Выберите игру заново."))
            }
            D::Choose(i, install) => {
                use super::home::GameAccess;
                let game = &self.games[i];
                d = d.child(line(85., game.title.clone()));
                let mut list = div()
                    .id("choose-sources")
                    .absolute()
                    .left(px(28.))
                    .top(px(119.))
                    .w(px(INNER))
                    .h(px(height - 166.))
                    .overflow_y_scroll();
                for (store, scope) in versions {
                    let source = &game.sources[scope.source];
                    let task = install && self.rt.transfers.iter().any(|t| t.matches(&source.target));
                    let detail = match self.installed_source_access(source) {
                        _ if task => "Загрузки",
                        GameAccess::Missing(_) | GameAccess::Retry => "Нет подтверждённой лицензии",
                        GameAccess::SignIn(_) => "Нужен вход",
                        GameAccess::Checking => "Проверка лицензии",
                        _ if self.needs_repair(source) => "Нужна проверка",
                        _ if source.dir.as_os_str().is_empty() && install => "Установить",
                        _ if source.dir.as_os_str().is_empty() => "Не установлена",
                        _ if install => "Играть",
                        _ => "Установлена",
                    };
                    let action = A::Ui(Cmd::SelectSource(i, scope.source, install));
                    let button = rect(0., 0., INNER, 48.)
                        .rounded(px(10.))
                        .bg(rgb(0x313131))
                        .child(glyph(16., 24., store.icon(), 19., WHITE));
                    let (button, right) = if let Target::File(path) = &source.target {
                        let file = path.file_name().unwrap_or_default().to_string_lossy();
                        let title = format!("Локальная · {file}");
                        let dir = source.dir.display().to_string();
                        (
                            button
                                .child(label(45., 14., INNER - 172., title, 14., MED, WHITE))
                                .child(label(45., 33., INNER - 172., dir, 12., REG, SOFT)),
                            INNER - 115.,
                        )
                    } else {
                        (
                            button.child(label(45., 24., 124., store.label(), 15., MED, WHITE)),
                            169.,
                        )
                    };
                    let button = button.child(
                        label(right, 24., INNER - right - 16., detail, 14., REG, SOFT)
                            .text_align(TextAlign::Right),
                    );
                    let Some(key) = self.game_copy_key(i, scope.source) else {
                        continue;
                    };
                    let button = bound_click(
                        format!("choose-{key}-{}-{install}-{task}-{detail}", scope.source),
                        button,
                        action,
                        cx,
                        None,
                        move |app| {
                            if !app.source_choices(i).contains(&(store, scope)) {
                                return None;
                            }
                            let selected = &app.games[i].sources[scope.source].target;
                            let busy = install && app.rt.transfers.iter().any(|t| t.matches(selected));
                            (task == busy).then_some(action)
                        },
                    )
                    .hover(|el| el.bg(rgb(0x414141)));
                    list = list.child(div().relative().w(px(INNER)).h(px(58.)).child(button));
                }
                d.child(list).child(line(
                    height - 27.,
                    "Источник можно сменить в свойствах игры.",
                ))
            }
            D::FreeLicense(ticket) => self.claim_content(d, ticket, cx),
            D::Prices(i) => {
                let g = &self.games[i];
                let (steam_id, epic) = self.stores(i);
                let prices = self.product_prices(i);
                let (best, _) = self.rt.rates.compare(&prices, self.region);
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
                            A::Ui(self.steam_offer_cmd(i, steam_id)),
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
                let free = self.epic_giveaway(i);
                d.child(
                    self.shop_click(
                        format!("check-epic-{i}"),
                        offer(
                            198.,
                            Store::Epic,
                            if free.is_some() {
                                "Бесплатно".into()
                            } else {
                                self.game_epic_price(i)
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
            D::Connect(store) => d
                .child(
                    rect(28., 80., INNER, 64.)
                        .text_size(px(16.))
                        .child(self.connect_message(store)),
                )
                .child(primary(
                    155.,
                    &format!("Подключить {}", store.label()),
                    A::Ui(Cmd::AddAccount(store)),
                    cx,
                )),
            D::SteamSetup => d
                .child(
                    rect(28., 80., INNER, 64.)
                        .text_size(px(16.))
                        .child(display_text(self.rt.steam_setup_label.clone())),
                )
                .when_some(self.rt.steam_setup_fraction, |d, ratio| {
                    d.child(navigation_meter(28., 134., INNER, ratio))
                })
                .child(primary(155., "Продолжить в фоне", A::Dismiss, cx)),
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
                    .child(line(111., "Источник и параметры запуска"));
                let mut sources = div()
                    .id("launch-sources")
                    .absolute()
                    .top(px(137.))
                    .left(px(28.))
                    .w(px(INNER))
                    .h(px(height
                        - if self.language_scope(i).is_some() {
                            344.
                        } else {
                            292.
                        }))
                    .overflow_y_scroll();
                for (n, source) in g.sources.iter().enumerate() {
                    let name = match &source.target {
                        Target::Steam(_) => "Steam".into(),
                        Target::Epic(_) => "Epic Games".into(),
                        Target::Xbox(_) => "Xbox".into(),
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
                    #[cfg(feature = "previews")]
                    let detail = if n == 0 && self.snapshot.as_deref() == Some("game-properties") {
                        r"D:\SteamLibrary\steamapps\common\Cyberpunk 2077".to_owned()
                    } else {
                        detail
                    };
                    let scope = self.play_scope(i, n);
                    let key = self.game_copy_key(i, n);
                    let parts = self.can_change_components(i, n);
                    let right = if scope.is_some() { INNER - 136. } else { INNER };
                    let width = if parts { right - 126. } else { right };
                    let source_button = click(
                        format!("src{n}-{key:?}"),
                        rect(0., 0., width, 47.)
                            .rounded(px(10.))
                            .bg(rgb(PANEL))
                            .border_1()
                            .border_color(rgb(if n == 0 { 0x555555 } else { 0x303030 }))
                            .child(glyph(
                                14.,
                                23.,
                                if n == 0 { "check" } else { "play" },
                                17.,
                                WHITE,
                            ))
                            .child(label(44., 14., width - 56., name, 14., MED, WHITE))
                            .child(label(44., 33., width - 56., detail, 12., REG, SOFT)),
                        A::Ui(Cmd::Primary(i, n)),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(HOVER)));
                    sources = sources.child(
                        div()
                            .relative()
                            .w(px(INNER))
                            .h(px(52.))
                            .child(source_button)
                            .when(parts, |d| {
                                d.child(btn(
                                    format!("source-components{n}-{key:?}"),
                                    width + 6.,
                                    0.,
                                    120.,
                                    47.,
                                    "Компоненты",
                                    "",
                                    A::Ui(Cmd::ManageComponents(i, n)),
                                    cx,
                                ))
                            })
                            .when_some(scope, |d, scope| {
                                d.child(btn(
                                    format!("play-settings{n}-{key:?}"),
                                    right + 6.,
                                    0.,
                                    130.,
                                    47.,
                                    "Параметры",
                                    "gear",
                                    A::Launch(scope, crate::install::play::Edit::Open),
                                    cx,
                                ))
                            }),
                    );
                }
                d = d.child(sources);
                if let Some(scope) = self.language_scope(i) {
                    let value = self.scope_language(scope).1;
                    d = d.child(
                        click(
                            "game-file-language",
                            rect(28., height - 198., INNER, 45.)
                                .rounded(px(10.))
                                .bg(rgb(0x303030))
                                .child(label(14., 22., 195., "Язык файлов Steam", 15., MED, WHITE))
                                .child(
                                    label(201., 22., INNER - 243., value, 15., REG, SOFT)
                                        .text_align(TextAlign::Right),
                                )
                                .child(glyph(INNER - 29., 22., "right", 16., SOFT)),
                            A::Show(D::Languages(scope)),
                            cx,
                        )
                        .hover(|e| e.bg(rgb(HOVER))),
                    );
                }
                let mut actions = Vec::new();
                if let Some(folder) = self.folder_shortcut(i) {
                    actions.push(("Папка игры", "folder", folder));
                }
                if g.store == Store::Local {
                    d = d.child(line(height - 115., "Файлы игры останутся на компьютере."));
                } else {
                    if self.needs_update_check(i) && self.update_setting(i).is_some() {
                        d = d
                            .child(line(
                                height - 125.,
                                "Для автообновления выберите «Проверить файлы»",
                            ))
                            .child(line(height - 103., "в меню игры."));
                    } else if let Some((token, key)) = self.update_setting(i) {
                        d = d.child(toggle(
                            "auto-update-game",
                            height - 145.,
                            "Обновлять автоматически",
                            !self.rt.prefs.manual_updates.contains(&key),
                            A::Ui(Cmd::AutoGame(i, token)),
                            cx,
                        ));
                    } else {
                        d = d.child(line(
                            height - 115.,
                            "Для запуска используется выбранная копия игры.",
                        ));
                    }
                    actions.push(("Хранилище", "disk", A::Go(P::Storage)));
                }
                actions.extend(self.removal_row(i));
                let step = (INNER + 8.) / actions.len().max(1) as f32;
                for (n, (title, icon, action)) in actions.into_iter().enumerate() {
                    d = d.child(btn(
                        format!("game-{icon}"),
                        28. + n as f32 * step,
                        height - 79.,
                        step - 8.,
                        46.,
                        title,
                        icon,
                        action,
                        cx,
                    ));
                }
                d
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
                    A::Ui(Cmd::StartPage(true)),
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
            D::Remove(_, key) => {
                let Some(prompt) = removal else { return div() };
                d = d
                    .child(label(28., 85., INNER, prompt.game, 17., MED, WHITE))
                    .child(line(112., prompt.copy))
                    .child(line(156., prompt.help[0]))
                    .child(line(181., prompt.help[1]));
                if let Some((button, icon, action)) = prompt.checked {
                    d = d.child(btn(
                        format!("remove-checked-{key}"),
                        28.,
                        276.,
                        INNER,
                        46.,
                        button,
                        icon,
                        action,
                        cx,
                    ));
                }
                if let Some((button, icon, action)) = prompt.next {
                    d.child(btn(
                        "keep-game", 28., 220., 150., 46., "Отмена", "back", A::Dismiss, cx,
                    ))
                    .child(btn(
                        format!("remove-{icon}-{key}"),
                        188.,
                        220.,
                        INNER - 160.,
                        46.,
                        button,
                        icon,
                        action,
                        cx,
                    ))
                } else {
                    d.child(primary(220., "Закрыть", A::Dismiss, cx))
                }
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
                let alias = (f.store == Store::Steam)
                    .then(|| self.steam_alias(f.id))
                    .flatten();
                let service = match alias.as_deref() {
                    Some(value) if !value.is_empty() => format!("Steam  ·  {value}"),
                    _ => f.store.label().to_string(),
                };
                d = d
                    .children(self.friend_profile_controls(i, W - 104., 19., cx))
                    .child(
                        rect(28., 74., 62., 62.).child(
                            self.steam_portrait(f.linked_steam.unwrap_or(f.id), 62.)
                                .unwrap_or_else(|| self.avatar(i, 62., true)),
                        ),
                    )
                    .child(label(110., 91., 226., f.name.clone(), 21., BOLD, WHITE))
                    .child(glyph(110., 122., f.store.icon(), 17., SOFT))
                    .child(label(136., 122., 199., service, 15., REG, SOFT));
                let (status, color) = self.contact_status(i);
                let width = if alias.is_some() { INNER - 132. } else { INNER };
                d = d.child(label(28., 175., width, status, 16., MED, color));
                if let (Some(_), Some(owner)) = (alias, self.rt.steam.id) {
                    d = d.child(btn(
                        "friend-steam-alias",
                        W - 150.,
                        137.,
                        122.,
                        36.,
                        "Псевдоним",
                        "",
                        A::Ui(Cmd::Social(crate::social_actions::Action::SteamAlias(
                            owner,
                            f.id,
                            self.rt.steam.generation,
                        ))),
                        cx,
                    ));
                }
                if f.store != Store::Local {
                    let id = if self.demo && f.id == 0 {
                        i as u64 + 1
                    } else {
                        f.id
                    };
                    d = d.child(chip(
                        "friend-message",
                        W - 150.,
                        84.,
                        122.,
                        "Написать",
                        true,
                        A::Ui(Cmd::Message(f.store, id)),
                        cx,
                    ));
                }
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
                                    A::Ui(Cmd::Product(Product::Steam(*id))),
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
                if self.current_friend(f.store, f.id).is_some() {
                    use crate::social_actions::Action;
                    let lobby = f.store == Store::Steam;
                    if lobby {
                        d = d.child(btn(
                            "friend-lobby",
                            28.,
                            height - 132.,
                            212.,
                            45.,
                            "Пригласить в лобби",
                            "game",
                            A::Ui(Cmd::Social(Action::Lobby(f.id))),
                            cx,
                        ));
                    }
                    d = d.child(btn(
                        "friend-remove",
                        if lobby { 251. } else { 28. },
                        height - 132.,
                        if lobby { 219. } else { INNER },
                        45.,
                        "Удалить из друзей",
                        "",
                        A::Ui(Cmd::Social(Action::Review(
                            f.store,
                            f.id,
                            dash_cm::FriendAction::Remove,
                        ))),
                        cx,
                    ));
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
                            A::Ui(Cmd::ProfileAction(9)),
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
                        A::Ui(Cmd::ProfileAction(9)),
                        cx,
                    ))
                }
            }
            D::Manage(i) => {
                d = d.child(line(81., self.games[i].title.clone()));
                let key = self.menu_key(i);
                let mut list = div()
                    .id(format!("manage-game-actions-{i}"))
                    .absolute()
                    .top(px(105.))
                    .left(px(28.))
                    .w(px(INNER))
                    .h(px(height - 130.))
                    .overflow_y_scroll();
                for (text, ic, action) in management {
                    let col = if ic == "bin" { 0xffaaaa } else { WHITE };
                    let hint = match action {
                        A::Ui(Cmd::Game(_, GameAction::Properties(Some(_)))) => "Параметры запуска",
                        A::Ui(Cmd::Game(_, GameAction::Details)) if self.games[i].owned => {
                            "Библиотека"
                        }
                        A::Show(D::GameFolders(_)) => "Выбрать копию",
                        _ => "",
                    };
                    let row = rect(0., 0., INNER, 46.)
                        .rounded(px(11.))
                        .bg(rgb(0x303030))
                        .child(glyph(14., 23., ic, 18., col))
                        .child(label(45., 23., 214., text, 15., MED, col))
                        .child(
                            label(259., 23., INNER - 274., hint, 13., REG, MUTED)
                                .text_align(TextAlign::Right),
                        );
                    list = list.child(
                        div().relative().w(px(INNER)).h(px(52.)).flex_none().child(
                            click(context::menu_row_id(key, text, action), row, action, cx)
                                .hover(|s| s.bg(rgb(HOVER))),
                        ),
                    );
                }
                d.child(list)
            }
            D::GameFolders(i) => {
                if folders.is_empty() {
                    d.child(line(100., "Папки этой игры больше недоступны."))
                } else {
                    let g = &self.games[i];
                    d = d.child(line(81., g.title.clone()));
                    let mut list = div()
                        .id("game-folders")
                        .absolute()
                        .top(px(105.))
                        .left(px(28.))
                        .w(px(INNER))
                        .h(px(height - 130.))
                        .overflow_y_scroll();
                    for (n, action) in folders {
                        let source = &g.sources[n];
                        let store = source.target.store();
                        let row = rect(0., 0., INNER, 59.)
                            .rounded(px(11.))
                            .bg(rgb(0x303030))
                            .child(glyph(14., 29., store.icon(), 20., WHITE))
                            .child(label(47., 19., INNER - 92., store.label(), 15., MED, WHITE))
                            .child(label(
                                47.,
                                40.,
                                INNER - 92.,
                                source.dir.display().to_string(),
                                13.,
                                REG,
                                SOFT,
                            ))
                            .child(glyph(INNER - 31., 29., "folder", 17., SOFT));
                        list = list.child(
                            div().relative().w(px(INNER)).h(px(65.)).flex_none().child(
                                click(
                                    context::menu_row_id(n as u64, "folder", action),
                                    row,
                                    action,
                                    cx,
                                )
                                .hover(|s| s.bg(rgb(HOVER))),
                            ),
                        );
                    }
                    d.child(list)
                }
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
                d.child(rect(28., 81., 80., 120.).child(library_poster(g, 80., 120., 9.)))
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

#[cfg(test)]
mod source_choice_tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::{AppContext, TestAppContext};

    fn local(file: &str) -> Launch {
        let path = std::path::PathBuf::from(file);
        Launch {
            dir: path.parent().unwrap().to_owned(),
            target: Target::File(path),
            bytes: 0,
        }
    }

    #[gpui::test]
    fn reordered_local_sources_do_not_inherit_the_previous_copy_click(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            window.focus(&a.focus, cx);
            a.demo = true;
            a.motion = false;
            a.goto(P::Games);
            a.games[0].owned = true;
            a.games[0].sources = vec![local(r"D:\First\Play.exe"), local(r"E:\Second\Play.exe")];
            a.rt.prefs.preferred.remove(&a.games[0].uid);
            assert!(a.choose_game_page(A::Go(P::Game(0))));
            a
        });
        ui.simulate_resize(gpui::size(px(1366.), px(768.)));
        ui.run_until_parked();
        let first = gpui::point(px(683.), px(386.));
        ui.simulate_mouse_down(first, MouseButton::Left, Default::default());
        app.update(ui, |a, cx| {
            a.games[0].sources.swap(0, 1);
            cx.notify();
        });
        ui.run_until_parked();
        ui.simulate_mouse_up(first, MouseButton::Left, Default::default());
        app.read_with(ui, |a, _| {
            assert!(a.popup == D::Choose(0, false));
            assert!(!a.rt.prefs.preferred.contains_key(&a.games[0].uid));
        });
        ui.simulate_click(first, Default::default());
        app.read_with(ui, |a, _| {
            assert!(a.page == P::Game(0));
            assert_eq!(
                a.rt.prefs.preferred[&a.games[0].uid],
                local(r"E:\Second\Play.exe").target
            );
        });
    }

    #[gpui::test]
    fn local_source_choice_asks_once_for_two_files_or_a_file_and_store(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.games[0].owned = true;
            let uid = a.games[0].uid.clone();
            let first = local(r"D:\Games\Standalone\Play.exe");
            for other in [
                local(r"E:\Second\Play.exe"),
                Launch {
                    target: Target::Steam(42),
                    dir: r"D:\Games\Store".into(),
                    bytes: 0,
                },
                Launch {
                    target: Target::Epic("ns:item:game".into()),
                    dir: Default::default(),
                    bytes: 0,
                },
            ] {
                a.games[0].sources = vec![first.clone(), other];
                for _ in 0..2 {
                    a.rt.prefs.preferred.remove(&uid);
                    assert!(a.needs_choice(0));
                    assert_eq!(a.source_choices(0).len(), 2);
                    let target = a.games[0].sources[0].target.clone();
                    a.rt.prefs.preferred.insert(uid.clone(), target);
                    assert!(!a.needs_choice(0));
                    a.games[0].sources.swap(0, 1);
                }
            }
        });
    }

    #[gpui::test]
    fn local_source_choice_ignores_aliases_and_rechecks_saved_file(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let uid = a.games[0].uid.clone();
            a.rt.prefs.preferred.remove(&uid);
            a.games[0].owned = true;
            let file = local(r"D:\Игры\Копия\Play.exe");
            a.games[0].sources = vec![
                file.clone(),
                local(r"d:/игры/копия/PLAY.EXE"),
                local(r"D:\Игры\Копия\Start.cmd"),
                local(r"D:\Игры\Копия\..\Test.exe"),
                Launch { dir: r"D:\Wrong".into(), ..local(r"D:\Other\Game.exe") },
                Launch {
                    target: Target::Xbox("fixture".into()),
                    dir: Default::default(),
                    bytes: 0,
                },
            ];
            assert!(!a.needs_choice(0));
            assert_eq!(a.source_choices(0).len(), 1);
            a.games[0].sources.push(Launch {
                target: Target::Steam(42),
                dir: r"d:\игры".into(),
                bytes: 0,
            });
            a.rt.prefs.preferred.insert(uid.clone(), file.target);
            assert!(a.needs_choice(0));
            let rows = a.source_choices(0);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].0, Store::Steam);
            a.games[0].sources.swap(0, 6);
            a.rt.prefs.preferred.remove(&uid);
            assert!(!a.needs_choice(0));
        });
    }

    #[gpui::test]
    fn local_source_choice_keeps_independent_copies_and_rejects_stale_rows(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.games[0].owned = true;
            a.games[0].sources = vec![
                Launch {
                    target: Target::Steam(42),
                    dir: r"D:\Games\Store".into(),
                    bytes: 0,
                },
                Launch {
                    target: Target::Epic("ns:item:game".into()),
                    dir: r"D:\Epic\Game".into(),
                    bytes: 0,
                },
                local(r"D:\Games\Standalone\Play.exe"),
                local(r"d:\games\standalone\PLAY.EXE"),
                local(r"E:\Other\Play.exe"),
                local(r"d:\GAMES\store\bin\Play.exe"),
                local(r"D:\Epic\Game\Play.exe"),
                local(r"D:\Games\Standalone\Play.cmd"),
            ];
            let rows = a.source_choices(0);
            assert_eq!(
                rows.iter().map(|(_, scope)| scope.source).collect::<Vec<_>>(),
                [0, 1, 2, 4]
            );
            let selected = rows[2];
            assert_eq!(selected.0, Store::Local);
            a.games[0].sources.swap(2, 4);
            assert!(!a.source_choices(0).contains(&selected));
            a.games[0].sources.swap(2, 4);
            a.games[0].sources[0].dir = r"D:\Games\Standalone".into();
            assert!(!a.source_choices(0).contains(&selected));
        });
    }

    #[gpui::test]
    fn choosing_an_updating_copy_opens_downloads_without_touching_the_queue(cx: &mut TestAppContext) {
        use crate::library::downloads::{Phase, Transfer};
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = true;
            a.goto(P::Games);
            a.games[0].owned = true;
            let file = local(r"D:\Fixture\Standalone\Play.exe");
            let steam = Launch {
                target: Target::Steam(42),
                dir: Default::default(),
                bytes: 0,
            };
            let mut active = Transfer::pending(steam.target.clone(), "Fixture".into(), None);
            active.phase = Phase::Downloading;
            a.rt.transfers = vec![active];
            a.games[0].sources = vec![file.clone(), steam];
            a.popup = D::Choose(0, true);
            a.command(Cmd::SelectSource(0, 1, true), cx);
            assert!(a.page == P::Downloads && a.popup == D::None);
            assert!(a.rt.transfers[0].phase == Phase::Downloading);
            assert_eq!(a.games[0].sources[0].target, file.target);
        });
    }

    #[gpui::test]
    fn local_source_choice_never_replaces_a_missing_preference_on_play_or_page_open(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.demo = true;
            a.goto(P::Games);
            let uid = a.games[0].uid.clone();
            let file = local(r"D:\Fixture\Standalone\Play.exe");
            let steam = Launch {
                target: Target::Steam(42),
                dir: Default::default(),
                bytes: 0,
            };
            a.games[0].owned = true;
            a.games[0].sources = vec![file.clone()];
            assert!(!a.needs_choice(0));
            a.rt.prefs.preferred.insert(uid.clone(), steam.target.clone());
            assert!(a.choose_game_page(A::Go(P::Game(0))));
            assert!(a.popup == D::Choose(0, false));
            a.command(Cmd::SelectSource(0, 0, false), cx);
            assert!(a.page == P::Game(0));
            assert_eq!(a.rt.prefs.preferred[&uid], file.target);
            assert!(!a.needs_choice(0));

            a.games[0].sources = vec![steam];
            assert!(a.needs_choice(0));
            a.execute(0, cx);
            assert!(a.popup == D::Choose(0, true));
            assert_eq!(a.rt.prefs.preferred[&uid], file.target);
            assert!(a.rt.starting.is_empty() && a.rt.transfers.is_empty());
        });
    }
}
