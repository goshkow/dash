use super::*;
use crate::artwork::grid::Item;

const PER_PAGE: usize = 6;

fn key_screen(mut d: Div, connected: bool, busy: bool, cx: &mut Cx) -> Div {
    let (symbol, tint, title, detail) = if connected {
        (
            "check",
            GREEN,
            "SteamGridDB подключён",
            "Ключ можно заменить или удалить с этого компьютера.",
        )
    } else {
        (
            "grid",
            WHITE,
            "Подключить SteamGridDB",
            "Выбирайте обложки, баннеры, логотипы и иконки прямо в DASH.",
        )
    };
    d = d.child(
        rect(26., 90., 768., 90.)
            .rounded(px(14.))
            .bg(rgb(0x2a2a2a))
            .child(
                rect(18., 19., 52., 52.)
                    .rounded(px(13.))
                    .bg(rgb(if connected { 0x334130 } else { 0x3b3b3b }))
                    .child(glyph(13., 26., symbol, 26., tint)),
            )
            .child(label(87., 33., 495., title, 18., BOLD, WHITE))
            .child(label(87., 58., 495., detail, 14., REG, SOFT))
            .when(connected, |box_| {
                box_.child(
                    btn(
                        "sgdb-disconnect",
                        610.,
                        24.,
                        138.,
                        42.,
                        "Отключить",
                        "",
                        A::Artwork(Edit::Disconnect),
                        cx,
                    )
                    .bg(rgb(0x393939)),
                )
            }),
    );
    for (n, y, heading, hint) in [
        (
            "1",
            237.,
            "Получите личный ключ API",
            "Скопируйте ключ из своего профиля SteamGridDB.",
        ),
        (
            "2",
            338.,
            if connected {
                "Замените ключ"
            } else {
                "Вставьте ключ из буфера обмена"
            },
            if connected {
                "DASH проверит новый ключ перед заменой."
            } else {
                "DASH проверит ключ перед сохранением."
            },
        ),
    ] {
        d = d
            .child(
                rect(40., y - 16., 32., 32.)
                    .rounded_full()
                    .bg(rgb(0x353535))
                    .child(label(0., 16., 32., n, 15., BOLD, WHITE).text_center()),
            )
            .child(label(88., y - 12., 440., heading, 16., MED, WHITE))
            .child(label(88., y + 13., 440., hint, 14., REG, MUTED));
    }
    let paste = if connected {
        "Вставить и заменить"
    } else {
        "Вставить и подключить"
    };
    d.child(rect(88., 287., 688., 1.).bg(rgb(EDGE)))
        .child(btn(
            "sgdb-profile",
            541.,
            215.,
            235.,
            44.,
            "Получить ключ",
            "external",
            A::Artwork(Edit::GetKey),
            cx,
        ))
        .child(
            click(
                "sgdb-paste",
                rect(541., 316., 235., 44.)
                    .rounded(px(11.))
                    .bg(rgb(WHITE))
                    .child(label(0., 22., 235., paste, 15., BOLD, BG).text_center()),
                A::Artwork(Edit::Connect),
                cx,
            )
            .hover(|s| s.bg(rgb(0xdddddd)))
            .when(busy, |s| s.opacity(0.5)),
        )
        .child(
            rect(26., 404., 768., 70.)
                .rounded(px(12.))
                .bg(rgb(0x1b1b1b))
                .child(glyph(22., 35., "lock", 20., MUTED))
                .child(label(
                    58.,
                    24.,
                    690.,
                    "Ключ сохраняется в Диспетчере учётных данных Windows.",
                    14.,
                    REG,
                    SOFT,
                ))
                .child(label(
                    58.,
                    46.,
                    690.,
                    "DASH отправляет его только при запросах к API SteamGridDB.",
                    13.,
                    REG,
                    MUTED,
                )),
        )
}

fn pager(
    mut d: Div,
    page: usize,
    more: bool,
    busy: bool,
    go: fn(usize) -> Edit,
    cx: &mut Cx,
) -> Div {
    for (x, icon, to) in [
        (634., "left", page.checked_sub(1)),
        (758., "right", page.checked_add(1).filter(|_| more)),
    ] {
        d = if let Some(target) = to.filter(|_| !busy) {
            d.child(btn(
                format!("sgdb-{icon}"),
                x,
                87.,
                36.,
                36.,
                "",
                icon,
                A::Artwork(go(target)),
                cx,
            ))
        } else {
            d.child(
                rect(x, 87., 36., 36.)
                    .rounded(px(10.))
                    .bg(rgb(0x282828))
                    .child(glyph(9., 18., icon, 18., 0x606060)),
            )
        };
    }
    d.child(
        label(
            670.,
            105.,
            88.,
            format!("Стр. {}", page.saturating_add(1)),
            14.,
            MED,
            SOFT,
        )
        .text_center(),
    )
}

impl Launcher {
    pub(super) fn artwork_gallery(&self, d: Div, cx: &mut Cx) -> Div {
        let a = &self.artwork;
        match a.screen {
            Screen::Home => return d,
            Screen::Key => return key_screen(d, a.connected, a.busy, cx),
            Screen::Search | Screen::Gallery => {}
        }
        let d = d.child(btn(
            "sgdb-key",
            582.,
            87.,
            36.,
            36.,
            "",
            "gear",
            A::Artwork(Edit::Key),
            cx,
        ));
        if a.screen == Screen::Search {
            return self.artwork_search(d, cx);
        }
        let page = a.page.as_ref();
        let title = page.map_or("Изображения", |p| p.title.as_str());
        let d = d
            .child(label(26., 105., 332., title.to_owned(), 17., MED, WHITE))
            .child(btn(
                "sgdb-search",
                370.,
                87.,
                204.,
                36.,
                "Найти другую игру",
                "search",
                A::Artwork(Edit::Search),
                cx,
            ));
        let mut d = pager(
            d,
            a.number,
            page.is_some_and(|p| p.more),
            a.busy,
            Edit::Page,
            cx,
        );
        let Some(page) = page.filter(|p| !p.items.is_empty()) else {
            return self.artwork_empty(d, cx);
        };
        for (i, item) in page.items.iter().take(PER_PAGE).enumerate() {
            let x = 26. + 260. * (i % 3) as f32;
            let y = 137. + 181. * (i / 3) as f32;
            let tile = rect(x, y, 248., 169.).rounded(px(12.)).bg(rgb(0x2d2d2d));
            let tile = self.artwork_tile(tile, item);
            d = if a.busy {
                d.child(tile.opacity(0.62))
            } else {
                d.child(
                    click(
                        format!("sgdb-image-{}", item.id),
                        tile,
                        A::Artwork(Edit::Item(i)),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(0x444444))),
                )
            };
        }
        d
    }

    fn artwork_tile(&self, d: Div, item: &Item) -> Div {
        let cover = self.artwork.slot == Slot::Cover;
        let (w, h) = if cover { (102., 153.) } else { (232., 121.) };
        let image = self.artwork_thumb(&item.thumb, w, h);
        let author = if item.author.is_empty() {
            format!("№ {}", item.id)
        } else {
            item.author.clone()
        };
        let dimensions = if item.width > 0 && item.height > 0 {
            format!("{} × {}", item.width, item.height)
        } else {
            String::new()
        };
        let d = d.child(
            rect(8., 8., w, h)
                .rounded(px(8.))
                .overflow_hidden()
                .bg(rgb(0x191919))
                .child(image),
        );
        if cover {
            d.child(label(123., 42., 115., author, 14., MED, WHITE))
                .child(label(123., 65., 115., dimensions, 13., REG, MUTED))
                .child(
                    rect(123., 112., 111., 34.)
                        .rounded(px(9.))
                        .bg(rgb(0x414141))
                        .child(label(0., 17., 111., "Выбрать", 14., MED, WHITE).text_center()),
                )
        } else {
            let width = if dimensions.is_empty() { 222. } else { 123. };
            d.child(label(13., 149., width, author, 14., MED, WHITE))
                .child(label(137., 149., 98., dimensions, 13., REG, MUTED).text_right())
        }
    }

    fn artwork_thumb(&self, url: &str, w: f32, h: f32) -> gpui::Img {
        #[cfg(feature = "previews")]
        if let Some(game) = url
            .strip_prefix("fixture:")
            .and_then(|key| self.games.iter().find(|g| g.key == key))
        {
            return art::picture(game.key, self.artwork.slot.kind(0), w, h, 8.)
                .object_fit(ObjectFit::Contain);
        }
        crate::artwork::thumb::picture(url, w, h)
    }

    fn artwork_search(&self, d: Div, cx: &mut Cx) -> Div {
        let a = &self.artwork;
        let input = rect(26., 84., 438., 42.)
            .id("sgdb-query")
            .cursor_text()
            .rounded(px(11.))
            .bg(rgb(0x191919))
            .border_1()
            .border_color(rgb(if a.busy { EDGE } else { 0x587691 }))
            .child(glyph(12., 20., "search", 18., MUTED))
            .child(rect(41., 4., 382., 32.).child(a.query.field("Название игры", !a.busy, 15.)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, e: &MouseDownEvent, _, cx| {
                    let a = &mut app.artwork;
                    if a.screen == Screen::Search && !a.busy {
                        if e.click_count > 1 {
                            a.query.select_all();
                        } else {
                            a.query.place(e.position.x, e.modifiers.shift);
                        }
                        cx.notify();
                    }
                }),
            );
        let d = d.child(input).child(btn(
            "sgdb-find",
            473.,
            87.,
            101.,
            36.,
            "Найти",
            "",
            A::Artwork(Edit::Find),
            cx,
        ));
        let start = a.match_page.saturating_mul(PER_PAGE);
        let more = a.matches.len() > start.saturating_add(PER_PAGE);
        let mut d = pager(d, a.match_page, more, a.busy, Edit::MatchPage, cx);
        if start >= a.matches.len() {
            return self.artwork_empty(d, cx);
        }
        for (i, entry) in a.matches.iter().skip(start).take(PER_PAGE).enumerate() {
            let tile = rect(26., 139. + i as f32 * 59., 768., 51.)
                .rounded(px(10.))
                .bg(rgb(0x2b2b2b))
                .child(glyph(16., 25., "game", 21., MUTED))
                .child(label(51., 25., 538., entry.name.clone(), 15., MED, WHITE))
                .child(
                    label(598., 25., 119., format!("№ {}", entry.id), 13., REG, MUTED).text_right(),
                )
                .child(glyph(735., 25., "right", 17., SOFT));
            d = if a.busy {
                d.child(tile.opacity(0.62))
            } else {
                d.child(
                    click(
                        format!("sgdb-result-{}", entry.id),
                        tile,
                        A::Artwork(Edit::Match(start + i)),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(0x3a3a3a))),
                )
            };
        }
        d
    }

    fn artwork_empty(&self, d: Div, cx: &mut Cx) -> Div {
        let a = &self.artwork;
        let search = a.screen == Screen::Search;
        let (symbol, title, hint) = if a.busy {
            (
                "clock",
                if search {
                    "Ищем игры"
                } else {
                    "Загружаем изображения"
                },
                "",
            )
        } else if search && a.query.text.trim().is_empty() {
            (
                "search",
                "Введите название игры",
                "Нажмите «Найти» или Enter, чтобы начать поиск.",
            )
        } else if a.error.is_some() {
            (
                "info",
                "Не удалось получить результаты",
                "Повторите запрос или проверьте настройки SteamGridDB.",
            )
        } else if search {
            (
                "search",
                "Поиск по названию",
                "Уточните название игры и нажмите «Найти» или Enter.",
            )
        } else {
            (
                "grid",
                "Нет подходящих изображений",
                "Попробуйте выбрать другую игру или сменить страницу.",
            )
        };
        let d = d
            .child(glyph(392., 238., symbol, 36., MUTED))
            .child(label(26., 286., 768., title, 18., MED, WHITE).text_center())
            .child(label(26., 313., 768., hint, 14., REG, MUTED).text_center());
        if a.busy || (search && (a.error.is_none() || a.query.text.trim().is_empty())) {
            return d;
        }
        let retry = if search {
            Edit::Find
        } else {
            Edit::Page(a.number)
        };
        d.child(btn(
            "sgdb-retry",
            326.,
            344.,
            168.,
            42.,
            "Повторить",
            "refresh",
            A::Artwork(retry),
            cx,
        ))
    }
}
