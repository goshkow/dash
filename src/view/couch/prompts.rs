use super::*;

fn binding(key: Pad, playstation: bool) -> (&'static str, &'static str) {
    let (label, xbox, ps) = match key {
        Pad::A => ("Enter", "prompts/a.svg", "prompts/ps/cross.svg"),
        Pad::B => ("Esc", "prompts/b.svg", "prompts/ps/circle.svg"),
        Pad::X => ("X", "prompts/x.svg", "prompts/ps/square.svg"),
        Pad::Y => ("Y", "prompts/y.svg", "prompts/ps/triangle.svg"),
        Pad::Start => ("F10", "prompts/menu.svg", "prompts/ps/options.svg"),
        Pad::Back => ("F1", "prompts/view.svg", "prompts/ps/create.svg"),
        Pad::LB => ("Q", "prompts/lb.svg", "prompts/ps/l1.svg"),
        Pad::RB => ("E", "prompts/rb.svg", "prompts/ps/r1.svg"),
        Pad::LT => ("PgUp", "prompts/lt.svg", "prompts/ps/l2.svg"),
        Pad::RT => ("PgDn", "prompts/rt.svg", "prompts/ps/r2.svg"),
        Pad::Left => ("←", "prompts/left.svg", "prompts/ps/left.svg"),
        Pad::Right => ("→", "prompts/right.svg", "prompts/ps/right.svg"),
        Pad::Up => ("↑", "prompts/up.svg", "prompts/ps/up.svg"),
        Pad::Down => ("↓", "prompts/down.svg", "prompts/ps/down.svg"),
    };
    (label, if playstation { ps } else { xbox })
}

fn key_metrics(scale: f32) -> (f32, f32) {
    let height = (24. * scale).round().max(18.);
    let size = (14. * scale).max(11.);
    (height, size)
}

pub(super) fn keycap(label: &'static str, scale: f32, light: bool) -> Div {
    let (height, size) = key_metrics(scale);
    let (fill, edge, ink) = if light {
        (0x10121712, 0x1012173d, NIGHT)
    } else {
        (0x151920db, 0xffffff5c, 0xf3f5f8)
    };
    // Let GPUI measure the glyphs. Esc, F10 and PgDn have different advances,
    // and single letters should stay as compact as the gamepad symbols.
    row()
        .flex_none()
        .justify_center()
        .min_w(px(height))
        .h(px(height))
        .px(px((5. * scale).round().max(3.)))
        .rounded(px(height * 0.25))
        .bg(rgba(fill))
        .border_1()
        .border_color(rgba(edge))
        .child(
            font(label, size, MED, ink)
                .line_height(px(height - 2.))
                .flex_none(),
        )
}

pub(super) fn caption(key: Pad, text: &'static str, scale: f32) -> &'static str {
    if scale < 0.9 {
        match (key, text) {
            (Pad::B, "Выйти из Big Picture") => "Выйти из режима",
            (Pad::Y, "Фильтры и порядок") => "Фильтры",
            _ => text,
        }
    } else {
        text
    }
}

pub(super) fn cap_for(key: Pad, keyboard: bool, playstation: bool, scale: f32, light: bool) -> Div {
    let (label, path) = binding(key, playstation);
    if keyboard {
        return keycap(label, scale, light);
    }
    let node = row().flex_none().justify_center();

    // Keep the Kenney viewBox proportions when GPUI rasterizes each alpha mask.
    let (width, height) = match key {
        Pad::LB | Pad::RB if playstation => (25., 27.5),
        Pad::LB | Pad::RB => (39., 26.),
        Pad::LT | Pad::RT if !playstation => (30., 27.5),
        _ => (28., 28.),
    };
    let round = matches!(key, Pad::A | Pad::B | Pad::X | Pad::Y)
        || (!playstation && matches!(key, Pad::Start | Pad::Back));
    let tint = match (key, playstation) {
        (Pad::A, true) => 0x7eacff,
        (Pad::B, true) => 0xff7278,
        (Pad::X, true) => 0xff96d2,
        (Pad::Y, true) => 0x53e2b9,
        (Pad::A, false) => 0x86d745,
        (Pad::B, false) => 0xff6859,
        (Pad::X, false) => 0x55bbff,
        (Pad::Y, false) => 0xffc332,
        _ if light && !round => NIGHT,
        _ => WHITE,
    };
    node.w(px(width * scale))
        .h(px(height * scale))
        .when(round, |d| d.rounded_full().bg(rgb(NIGHT)))
        .when(playstation && round && light, |d| d.p(px(scale)))
        .child(svg().path(path).size_full().text_color(rgb(tint)))
}

pub(super) fn controller_icon(supported: bool, size: f32) -> Div {
    let (path, tint) = if supported {
        ("prompts/controller.svg", 0x7ce794)
    } else {
        ("prompts/controller-off.svg", 0xff7676)
    };
    div()
        .flex_none()
        .size(px(size))
        .child(svg().path(path).size_full().text_color(rgb(tint)))
}

#[cfg(test)]
mod tests {
    use super::{binding, caption, key_metrics, Pad};

    #[test]
    fn keycaps_stay_legible_and_fit_the_gamepad_row() {
        for scale in [0.68, 0.78, 0.87, 1., 1.25, 1.75, 2., 3.] {
            let (h, font) = key_metrics(scale);
            assert!(font >= 11. && font * 1.25 <= h - 2.);
            assert!(h <= 28. * scale);
        }
    }

    #[test]
    fn narrow_footer_preserves_actions_and_active_filters() {
        for (key, long, short) in [
            (Pad::B, "Выйти из Big Picture", "Выйти из режима"),
            (Pad::Y, "Фильтры и порядок", "Фильтры"),
            (Pad::B, "Сбросить поиск", "Сбросить поиск"),
            (Pad::Y, "Играют друзья", "Играют друзья"),
            (Pad::A, "Отменить запуск", "Отменить запуск"),
        ] {
            assert_eq!(caption(key, long, 0.68), short);
            assert_eq!(caption(key, long, 1.), long);
        }
    }

    #[test]
    fn prompts_follow_keyboard_and_controller_positions() {
        for (input, label, xbox, ps) in [
            ("enter", "Enter", "a", "cross"),
            ("escape", "Esc", "b", "circle"),
            ("x", "X", "x", "square"),
            ("y", "Y", "y", "triangle"),
            ("f10", "F10", "menu", "options"),
            ("f1", "F1", "view", "create"),
            ("q", "Q", "lb", "l1"),
            ("e", "E", "rb", "r1"),
            ("pageup", "PgUp", "lt", "l2"),
            ("pagedown", "PgDn", "rt", "r2"),
            ("left", "←", "left", "left"),
            ("right", "→", "right", "right"),
            ("up", "↑", "up", "up"),
            ("down", "↓", "down", "down"),
        ] {
            let key = crate::gamepad::keyboard(input).unwrap();
            for (playstation, expected) in [
                (false, format!("prompts/{xbox}.svg")),
                (true, format!("prompts/ps/{ps}.svg")),
            ] {
                let (text, path) = binding(key, playstation);
                assert_eq!(text, label);
                assert_eq!(path, expected);
                let file = crate::art::Files::get(path).unwrap_or_else(|| panic!("missing {path}"));
                assert!(file.data.starts_with(b"<svg "), "{path}");
            }
        }
    }

    #[test]
    fn russian_keys_use_the_same_prompts() {
        for (input, key) in [("ч", Pad::X), ("н", Pad::Y), ("й", Pad::LB), ("у", Pad::RB)] {
            assert_eq!(crate::gamepad::keyboard(input), Some(key));
        }
    }
}
