use super::*;
use crate::{
    controls::{Change, Level, Settings, Symbols},
    gamepad::Button as Pad,
};

/// Render the two navigation layouts at the same scale and preserve the tab selection
/// when the application reflows from a side bar into a top bar.
pub(super) fn navigation(w: f32, y: f32, at_top: bool, cx: &mut Cx) -> (Div, f32) {
    let h = if w < 640. { 138. } else { 162. };
    let mut group = rect(0., y, w, h);
    let cell = (w - 14.) * 0.5;
    for (i, (top, title)) in [(true, "Меню сверху"), (false, "Меню слева")]
        .into_iter()
        .enumerate()
    {
        let active = top == at_top;
        let mut option = panel(i as f32 * (cell + 14.), 0., cell, h, 16.)
            .when(active, |d| d.bg(rgb(0x2a2a2a)).border_color(rgb(0x9a9a9a)))
            .child(label(17., h - 25., cell - 55., title, 15., MED, WHITE));
        let width = (cell - 34.).min(280.);
        let height = h - 63.;
        let mut example = rect((cell - width) / 2., 15., width, height)
            .rounded(px(8.))
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(0x393939));
        let aside = if top { 0. } else { width * 0.28 };
        let header = if top { height * 0.23 } else { 0. };
        let dim = if active { 0xe5e5e5 } else { 0x8b8b8b };
        let rail = rect(
            1.,
            1.,
            if top { width - 4. } else { aside },
            if top { header } else { height - 4. },
        )
        .rounded(px(7.))
        .bg(rgb(0x242424));
        example = example.child(rail);
        for n in 0..4 {
            let item = if top {
                rect(
                    10. + n as f32 * width * 0.163,
                    header * 0.5,
                    width * 0.12,
                    4.,
                )
            } else {
                rect(8., 10. + n as f32 * height * 0.2, aside - 14., 4.)
            };
            example =
                example.child(
                    item.rounded_full()
                        .bg(rgb(if n == 1 { dim } else { 0x525252 })),
                );
        }
        let x = aside + 8.;
        let used = width - x - 10.;
        let hero = (height - header) * 0.46;
        example = example.child(
            rect(x, header + 7., used, hero)
                .rounded(px(5.))
                .bg(rgb(if active { 0x415369 } else { 0x32353a }))
                .child(
                    rect(7., hero * 0.28, used * 0.28, 4.)
                        .rounded_full()
                        .bg(rgb(dim)),
                )
                .child(
                    rect(7., hero * 0.58, used * 0.16, 4.)
                        .rounded_full()
                        .bg(rgb(0x8d959f)),
                ),
        );
        let item_w = (used - 15.) / 4.;
        for n in 0..4 {
            example = example.child(
                rect(
                    x + (item_w + 5.) * n as f32,
                    header + hero + 12.,
                    item_w,
                    (height - header - hero - 21.).max(5.),
                )
                .rounded(px(4.))
                .bg(rgb(0x3e3e3e)),
            );
        }
        option = option.child(example).child(
            rect(cell - 38., h - 36., 21., 21.)
                .rounded_full()
                .border_1()
                .border_color(rgb(if active { WHITE } else { 0x6a6a6a }))
                .when(active, |node| {
                    node.bg(rgb(WHITE)).child(glyph(3., 9.5, "check", 13., BG))
                }),
        );
        group = if active {
            group.child(option)
        } else {
            group.child(
                click(format!("settings-navigation-{i}"), option, A::TopNav, cx)
                    .hover(|e| e.bg(rgb(0x2e2e2e)).border_color(rgb(0x606060))),
            )
        };
    }
    (group, h)
}

const STACK_SELECTORS_BELOW: f32 = 600.;

fn selector_height(w: f32) -> f32 {
    if w < STACK_SELECTORS_BELOW {
        100.
    } else if w < 720. {
        58.
    } else {
        66.
    }
}

fn selector(
    y: f32,
    w: f32,
    id: &str,
    label_text: &str,
    values: [(&str, Change, bool); 3],
    cx: &mut Cx,
) -> Div {
    let stacked = w < STACK_SELECTORS_BELOW;
    let h = selector_height(w);
    let x = if stacked { 15. } else { (w - 458.).max(234.) };
    let width = w - x - 14.;
    let cell = (width - 8.) / 3.;
    let mut group = rect(x, if stacked { 44. } else { h / 2. - 22. }, width, 44.)
        .rounded(px(12.))
        .bg(rgb(BG));
    for (i, (title, change, selected)) in values.into_iter().enumerate() {
        let item = rect(4. + cell * i as f32, 4., cell, 36.)
            .rounded(px(9.))
            .flex()
            .items_center()
            .justify_center()
            .when(selected, |d| d.bg(rgb(0x454545)))
            .child(font(
                title.to_owned(),
                if cell < 109. { 12. } else { 14. },
                MED,
                if selected { WHITE } else { SOFT },
            ));
        group = if selected {
            group.child(item)
        } else {
            group.child(
                click(
                    format!("settings-{id}-{i}"),
                    item,
                    A::Ui(Cmd::Controls(change)),
                    cx,
                )
                .hover(|d| d.bg(rgb(HOVER))),
            )
        };
    }
    rect(0., y, w, h)
        .child(rect(18., 0., w - 36., 1.).bg(rgba(0xffffff12)))
        .child(label(
            19.,
            if stacked { 22. } else { h / 2. },
            if stacked { w - 38. } else { x - 26. },
            label_text.to_owned(),
            15.,
            MED,
            WHITE,
        ))
        .child(group)
}

pub(super) fn interface_volume(app: &Launcher, w: f32, y: f32, cx: &mut Cx) -> Div {
    let prefs = &app.rt.prefs;
    let level = prefs.couch_volume();
    let icon = if level == 0 { "volume-off" } else { "volume" };
    let meter = if w >= 530. { (w - 415.).min(208.) } else { 0. };
    let left = w - 164. - meter;
    let mut row = panel(0., y, w, 64., 16.)
        .child(glyph(20., 32., icon, 19., SOFT))
        .child(label(51., 32., left - 62., "Звуки меню", 16., MED, WHITE))
        .child(
            label(
                w - 129.,
                32.,
                74.,
                prefs.couch_volume_label(),
                15.,
                MED,
                WHITE,
            )
            .text_align(TextAlign::Center),
        );
    if meter > 0. {
        let length = meter - 18.;
        row = row.child(
            rect(left + 50., 29., length, 6.)
                .rounded_full()
                .bg(rgb(0x454545))
                .when(level != 0, |track| {
                    track.child(
                        rect(0., 0., length * f32::from(level) / 100., 6.)
                            .rounded_full()
                            .bg(rgb(WHITE)),
                    )
                }),
        );
    }
    for (forward, x, sign) in [(false, left, "−"), (true, w - 55., "+")] {
        row = row.child(btn(
            format!("menu-volume-{forward}"),
            x,
            14.,
            36.,
            36.,
            sign,
            "",
            A::Ui(Cmd::CouchVolume(forward)),
            cx,
        ));
    }
    row
}

pub(super) fn controller(app: &Launcher, w: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
    use Level::*;
    let Settings {
        symbols,
        sensitivity,
        repeat,
    } = app.rt.prefs.controls;
    let stacked = w < STACK_SELECTORS_BELOW;
    let row = selector_height(w);
    let header = if w < 720. { 66. } else { 80. };
    let h = 3. * row + header;
    let hints = app.rt.prefs.controls.hints(false, app.rt.couch.playstation);
    let mut head = rect(0., 0., w, header)
        .flex()
        .items_center()
        .px(px(20.))
        .justify_between();
    for (key, action) in [
        (Pad::A, "Выбрать"),
        (Pad::B, "Назад"),
        (Pad::X, "Действия"),
        (Pad::Start, "Меню"),
    ] {
        head = head.child(
            div()
                .flex()
                .items_center()
                .gap(px(if stacked { 6. } else { 10. }))
                .child(crate::view::pad_cap(
                    key,
                    hints,
                    if stacked { 0.8 } else { 1. },
                    false,
                ))
                .child(font(action, if stacked { 13. } else { 15. }, MED, WHITE)),
        );
    }
    let choice = [
        ("Авто", Symbols::Auto),
        ("Xbox", Symbols::Xbox),
        ("PlayStation", Symbols::PlayStation),
    ]
    .map(|(name, v)| (name, Change::Symbols(v), symbols == v));
    let stick = [("Низкая", Low), ("Средняя", Standard), ("Высокая", High)]
        .map(|(name, v)| (name, Change::Sensitivity(v), sensitivity == v));
    let speed = [("Медленно", Low), ("Обычно", Standard), ("Быстро", High)]
        .map(|(name, v)| (name, Change::Repeat(v), repeat == v));
    let panel = panel(0., 0., w, h, 16.)
        .child(head)
        .child(selector(header, w, "symbols", "Значки кнопок", choice, cx))
        .child(selector(
            header + row,
            w,
            "sensitivity",
            "Чувствительность стика",
            stick,
            cx,
        ))
        .child(selector(
            header + row * 2.,
            w,
            "repeat",
            "Повтор при удержании",
            speed,
            cx,
        ));
    let d = rect(0., y, w, h + 60.)
        .child(panel)
        .child(label(
            3.,
            h + 31.,
            w - 152.,
            if stacked {
                "Только для управления DASH."
            } else {
                "Настройки геймпада действуют только в DASH."
            },
            14.,
            REG,
            MUTED,
        ))
        .child(btn(
            "reset-controls",
            w - 134.,
            h + 13.,
            134.,
            37.,
            "Сбросить",
            "history",
            A::Ui(Cmd::Controls(Change::Reset)),
            cx,
        ));
    (d, h + 60.)
}

pub(super) fn note(
    w: f32,
    y: f32,
    symbol: &str,
    summary: impl Into<SharedString>,
    detail: &'static str,
) -> Div {
    // Let long runtime messages (e.g. unavailable hotkeys) wrap on narrow windows.
    rect(0., y, w, 62.)
        .child(glyph(3., 11., symbol, 17., MUTED))
        .child(
            rect(29., 0., w - 33., 62.)
                .flex()
                .flex_col()
                .gap(px(2.))
                .text_size(px(14.))
                .line_height(px(20.))
                .child(div().text_color(rgb(SOFT)).child(display_text(summary)))
                .child(div().text_color(rgb(MUTED)).child(display_text(detail))),
        )
}
