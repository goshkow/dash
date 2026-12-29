use super::*;
use crate::profile::editor::exhibits::favorite::{Entry, Picker};

pub(super) fn banner(app: u32, w: f32, h: f32) -> Option<Div> {
    let item = Item {
        app,
        image: if cfg!(feature = "previews") {
            String::new()
        } else {
            format!("https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/{app}/header.jpg")
        },
        ..Default::default()
    };
    thumbnail(&item, w, h)
}

fn game(g: &Entry, w: f32, h: f32) -> Div {
    let mut tile = rect(0., 0., w, h);
    let image_w = if w >= 252. { 84. } else { 42. };
    let image = if image_w == 84. {
        banner(g.app, image_w, 46.)
    } else {
        None
    };
    if let Some(image) = image {
        tile = tile.child(image.top(px((h - 46.) / 2.)));
    } else {
        tile = tile.child(rect(0., (h - 42.) / 2., 42., 42.).child(picture(
            "",
            art::Kind::AppIcon(g.app),
            42.,
            42.,
            6.,
        )));
    }
    let x = image_w + 10.;
    tile.child(label(
        x,
        h / 2. - 10.,
        w - x,
        g.name.clone(),
        15.,
        MED,
        WHITE,
    ))
    .child(label(
        x,
        h / 2. + 11.,
        w - x,
        crate::model::duration(g.minutes),
        13.,
        REG,
        SOFT,
    ))
}

pub(super) fn selection(
    s: &State,
    k: Key,
    row: Option<&Showcase>,
    app: u32,
    width: f32,
    allowed: &dyn Fn(u32, &str) -> bool,
) -> Div {
    let mut tile = rect(12., 52., width, 48.).rounded(px(4.));
    let w = if s.phase == Phase::Ready {
        width - 94.
    } else {
        width
    };
    if let Some(g) = s.game_selection(k, 0).filter(|g| allowed(g.app, &g.name)) {
        tile = tile.child(game(g, w, 48.));
    } else if let Some(row) = row.filter(|r| {
        r.items
            .iter()
            .any(|g| g.app == app && allowed(app, &g.title))
    }) {
        tile = tile.child(preview(row, w, allowed));
    } else {
        let caption = if app == 0 {
            "Игра не выбрана".to_string()
        } else if allowed(app, "") {
            format!("Steam · {app}")
        } else {
            "Игра скрыта".to_string()
        };
        tile = tile.child(label(8., 24., w - 8., caption, 14., REG, SOFT));
    }
    if s.phase == Phase::Ready {
        let title = if s.games.as_ref().is_some_and(|p| p.key == k) {
            "Закрыть"
        } else {
            "Выбрать"
        };
        tile =
            tile.child(label(w + 8., 24., 80., title, 14., MED, BLUE).text_align(TextAlign::Right));
    }
    tile
}

pub(super) fn section(s: &State, page: &Picker, w: f32, cx: &mut Cx) -> (Div, f32) {
    let stamp = s.token;
    let pages = page.pages();
    let cols = if w >= 542. { 2 } else { 1 };
    let gap = 6.;
    let width = (w - 24. + gap) / cols as f32 - gap;
    let mut frame = rect(0., 0., w, 0.).rounded(px(6.)).bg(rgba(0x0d1824f2));
    let mut top = 0.;
    if let Some(slots) = s.draft.collection(page.key) {
        let active = page.slot + 1;
        let columns = ((w - 24.) / 35.).floor().max(1.) as usize;
        let height = 35. * slots.len().div_ceil(columns) as f32;
        frame = frame.child(label(
            12.,
            24.,
            w - 145.,
            format!("Место {active}  ·  Переместить в"),
            14.,
            MED,
            WHITE,
        ));
        if page.can_clear() {
            frame = frame.child(button(
                w - 120.,
                6.,
                108.,
                "Очистить",
                Action::ClearSlot,
                s,
                cx,
            ));
        }
        for i in 0..slots.len() {
            let from = i == page.slot;
            let available = page.can_exchange(i);
            let tile = rect(
                12. + (i % columns) as f32 * 35.,
                46. + (i / columns) as f32 * 35.,
                30.,
                30.,
            )
            .rounded(px(5.))
            .bg(rgba(if from { 0x1977beff } else { 0xffffff10 }))
            .child(
                label(
                    0.,
                    15.,
                    30.,
                    (i + 1).to_string(),
                    14.,
                    MED,
                    if from {
                        WHITE
                    } else if available {
                        BLUE
                    } else {
                        SOFT
                    },
                )
                .text_align(TextAlign::Center),
            );
            frame = if available {
                frame.child(control(
                    tile,
                    format!("swap-{}-{i}", page.slot),
                    Action::Exchange(i),
                    s,
                    cx,
                ))
            } else {
                frame.child(tile)
            };
        }
        let hint = if page.can_clear() {
            "Alt + ← / →  ·  Переместить     Alt + Del  ·  Очистить"
        } else {
            "Alt + ← / →  ·  Переместить"
        };
        frame = frame.child(label(12., 57. + height, w - 24., hint, 12., REG, SOFT));
        top = 68. + height;
    }
    let search = rect(12., top + 12., w - 24., 38.)
        .id("favorite-search")
        .rounded(px(5.))
        .bg(rgba(0x00000055))
        .border_1()
        .border_color(rgb(BLUE))
        .child(glyph(11., 19., "search", 16., SOFT))
        .child(rect(36., 4., w - 71., 30.).child(page.search.field(
            "Поиск по моим играм Steam",
            true,
            14.,
        )))
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |me, e: &MouseDownEvent, _, cx| {
                me.exhibit_game_cursor(stamp, e);
                cx.stop_propagation();
                cx.notify();
            }),
        );
    frame = frame.child(search);
    let current = s.draft.selected_app(page.key, page.slot);
    let mut count = 0;
    for (i, g) in page.visible().enumerate() {
        let x = 12. + (width + gap) * (i % cols) as f32;
        let y = top + 60. + 64. * (i / cols) as f32;
        let selected = current == Some(g.app);
        let mut tile = rect(x, y, width, 58.)
            .rounded(px(5.))
            .bg(rgba(if selected { 0x1d4764ff } else { 0xffffff0a }))
            .child(game(g, width - 38., 58.).left(px(6.)));
        if selected {
            tile = tile.child(glyph(width - 25., 29., "check", 15., BLUE));
        }
        frame = frame.child(control(
            tile,
            format!("game-{i}"),
            Action::ChooseGame(g.app),
            s,
            cx,
        ));
        count = i + 1;
    }
    let mut y = top + 60. + 64. * count.div_ceil(cols) as f32;
    if pages == 0 {
        let note = if page.search.text.is_empty() && page.key.0 == 2 {
            "Нет других доступных игр для этой витрины."
        } else if page.search.text.is_empty() {
            "Нет доступных личных лицензий Steam."
        } else {
            "Игр с таким названием нет."
        };
        frame = frame.child(label(14., y + 15., w - 28., note, 14., REG, SOFT));
        y += 34.;
    } else if pages > 1 {
        frame = frame.child(label(
            14.,
            y + 17.,
            w - 118.,
            format!("{} из {pages}", page.page + 1),
            14.,
            MED,
            SOFT,
        ));
        for (next, icon, x, enabled) in [
            (false, "left", w - 90., page.page > 0),
            (true, "right", w - 48., page.page + 1 < pages),
        ] {
            if enabled {
                let tile = rect(x, y, 36., 34.)
                    .rounded(px(4.))
                    .bg(rgba(0xffffff16))
                    .child(glyph(10., 17., icon, 16., WHITE));
                frame = frame.child(control(
                    tile,
                    format!("game-page-{icon}"),
                    Action::GamePage(next),
                    s,
                    cx,
                ));
            }
        }
        y += 36.;
    }
    let h = y + 8.;
    (frame.h(px(h)), h)
}
