use super::*;
use crate::install::play::{Edit, Scope};

impl Launcher {
    pub(super) fn artwork_properties_game(&self) -> Option<usize> {
        let i = match self.popup {
            D::Sources(i) => i,
            D::LaunchOptions(scope)
                if self.play_draft.as_ref().is_some_and(|d| !d.picker)
                    && self.play_scope(scope.game, scope.source) == Some(scope) =>
            {
                scope.game
            }
            _ => return None,
        };
        self.games
            .get(i)
            .filter(|game| self.visible(game))
            .map(|_| i)
    }

    pub(super) fn play_panel(&self, mut d: Div, scope: Scope, cx: &mut Cx) -> Div {
        let Some(draft) = self
            .play_draft
            .as_ref()
            .filter(|_| self.play_scope(scope.game, scope.source) == Some(scope))
        else {
            return d;
        };
        let action = |e| A::Launch(scope, e);
        let game = &self.games[scope.game];
        let store = game.sources[scope.source].target.store();
        let epic = store == Store::Epic;
        let local = draft.local_file.as_deref();
        let title = if local.is_some() {
            "Файл запуска"
        } else if epic {
            "Язык запуска"
        } else {
            "Вариант запуска"
        };
        d = d
            .child(glyph(29., 81., store.icon(), 18., WHITE))
            .child(label(
                55.,
                81.,
                INNER - 28.,
                format!("{}  ·  {}", store.label(), game.title),
                15.,
                MED,
                SOFT,
            ));

        if draft.picker && local.is_none() {
            d = d
                .child(btn(
                    "play-return",
                    28.,
                    110.,
                    36.,
                    36.,
                    "",
                    "back",
                    action(Edit::Back),
                    cx,
                ))
                .child(label(77., 128., INNER - 54., title, 17., BOLD, WHITE));
            let mut list = div()
                .absolute()
                .left(px(28.))
                .top(px(159.))
                .w(px(INNER))
                .h(px(272.))
                .id("play-choices")
                .overflow_y_scroll();
            for (index, (id, name)) in std::iter::once((None, "По умолчанию"))
                .chain(
                    draft
                        .choices
                        .iter()
                        .map(|(id, name)| (Some(id), name.as_str())),
                )
                .enumerate()
            {
                let active = draft.mode.as_ref() == id;
                list = list.child(
                    click(
                        format!("mode-{index}"),
                        div()
                            .relative()
                            .w(px(INNER))
                            .h(px(42.))
                            .mb(px(5.))
                            .rounded(px(11.))
                            .bg(rgb(if active { 0x3e4c5c } else { 0x303030 }))
                            .child(label(
                                15.,
                                21.,
                                INNER - 55.,
                                name.to_string(),
                                15.,
                                MED,
                                WHITE,
                            ))
                            .when(active, |s| {
                                s.child(glyph(INNER - 30., 21., "check", 16., 0xb3daff))
                            }),
                        action(Edit::Choose(index)),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                );
            }
            return d.child(list);
        }

        let enabled = local.is_none()
            && !draft.waiting
            && (!draft.choices.is_empty() || draft.mode.is_some());
        let value = if let Some(file) = local {
            file
        } else if draft.waiting {
            "Проверяем файлы…"
        } else {
            draft.choice().unwrap_or("Недоступен")
        };
        let selector = rect(28., 111., INNER, 62.)
            .rounded(px(13.))
            .bg(rgb(0x303030))
            .child(label(16., 18., INNER - 58., title, 13., REG, SOFT))
            .child(label(
                16.,
                42.,
                INNER - if enabled { 58. } else { 32. },
                value.to_owned(),
                16.,
                MED,
                WHITE,
            ));
        d = if enabled {
            d.child(
                click(
                    "choose-mode",
                    selector.child(glyph(INNER - 31., 31., "right", 17., SOFT)),
                    action(Edit::Picker),
                    cx,
                )
                .hover(|s| s.bg(rgb(HOVER))),
            )
        } else {
            d.child(selector)
        };
        let note = if local.is_some() {
            "Параметры применятся при следующем запуске этого файла."
        } else if epic {
            "Язык применится, если его поддерживает игра."
        } else if draft.waiting {
            "Ищем варианты для этой установки."
        } else if draft.choices.is_empty() {
            "Других вариантов для этой установки нет."
        } else {
            "Доступны варианты Steam для установленной версии."
        };
        let invalid = draft.validation();
        let hint = draft.hint.or(invalid);
        d = d
            .child(label(30., 191., INNER, note, 13., REG, SOFT))
            .child(label(28., 223., 223., "Аргументы игры", 16., MED, WHITE))
            .when(!draft.editor.text.is_empty(), |d| {
                d.child(btn(
                    "play-clear",
                    266.,
                    208.,
                    98.,
                    30.,
                    "Очистить",
                    "",
                    action(Edit::Clear),
                    cx,
                ))
            })
            .child(btn(
                "play-paste",
                372.,
                208.,
                98.,
                30.,
                "Вставить",
                "",
                action(Edit::Paste),
                cx,
            ))
            .child(
                rect(28., 246., INNER, 45.)
                    .id("play-args")
                    .cursor_text()
                    .rounded(px(11.))
                    .bg(rgb(0x191919))
                    .border_1()
                    .border_color(rgb(if hint.is_some() { 0xa66c46 } else { 0x587691 }))
                    .child(rect(13., 6., INNER - 26., 31.).child(draft.editor.field(
                        if local.is_some() {
                            "-windowed -w 1920 -h 1080"
                        } else if epic {
                            "-dx12 -ResX=1920 -ResY=1080"
                        } else {
                            "-novid +fps_max 144"
                        },
                        true,
                        15.,
                    )))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |app, e: &MouseDownEvent, _, cx| {
                            if app.popup == D::LaunchOptions(scope) {
                                if let Some(draft) = app.play_draft.as_mut() {
                                    draft.hint = None;
                                    if e.click_count > 1 {
                                        draft.editor.select_all()
                                    } else {
                                        draft.editor.place(e.position.x, e.modifiers.shift)
                                    }
                                    cx.notify();
                                }
                            }
                        }),
                    ),
            );

        for (i, &(flag, name)) in crate::install::play::FLAGS.iter().enumerate() {
            let span = [108., 158., 160.][i];
            let x = [28., 144., 310.][i];
            let active = draft.active(flag);
            d = d.child(
                btn(
                    format!("play-flag-{i}"),
                    x,
                    302.,
                    span,
                    36.,
                    name,
                    if active { "check" } else { "" },
                    action(Edit::Toggle(flag)),
                    cx,
                )
                .when(active, |row| row.bg(rgb(0x384d62))),
            );
        }
        d = d
            .child(label(
                28.,
                359.,
                INNER,
                hint.unwrap_or("Введите параметры через пробел. Enter сохранит изменения."),
                13.,
                REG,
                if hint.is_some() { 0xffc28c } else { SOFT },
            ))
            .child(btn(
                "play-return",
                28.,
                384.,
                48.,
                44.,
                "",
                "back",
                action(Edit::Back),
                cx,
            ))
            .child(btn(
                "play-reset",
                84.,
                384.,
                125.,
                44.,
                "Сбросить всё",
                "",
                action(Edit::Reset),
                cx,
            ));
        let confirm = rect(217., 384., 253., 44.)
            .rounded(px(12.))
            .bg(rgb(WHITE))
            .flex()
            .items_center()
            .justify_center()
            .child(font("Сохранить", 16., BOLD, BG));
        if invalid.is_none() {
            d.child(
                click("save-play-options", confirm, action(Edit::Save), cx)
                    .hover(|s| s.bg(rgb(0xdcdcdc))),
            )
        } else {
            d.child(confirm.opacity(0.38))
        }
    }
}

#[cfg(test)]
use ::core::prelude::v1::test;
#[cfg(test)]
#[gpui::test]
fn local_properties_show_the_executable_without_a_picker_and_save_flags(
    cx: &mut gpui::TestAppContext,
) {
    let (app, ui) = cx.add_window_view(|w, cx| {
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        let mut a = Launcher::new(focus, std::time::Instant::now());
        a.rt = crate::runtime::Runtime::preview();
        a.motion = false;
        a.games[0].owned = true;
        a.games[0].store = Store::Local;
        a.games[0].sources = vec![crate::model::Launch {
            target: Target::File(r"D:\Games\Demo\Моя игра.exe".into()),
            dir: r"D:\Games\Demo".into(),
            bytes: 42,
        }];
        a.goto(crate::P::Games);
        a.popup = D::Sources(0);
        a
    });
    ui.simulate_resize(size(px(920.), px(600.)));
    let x = (920. - W) / 2.;
    ui.simulate_click(point(px(x + 400.), px(128. + 160.)), Default::default());
    ui.simulate_click(point(px(x + 260.), px(72. + 140.)), Default::default());
    ui.simulate_click(point(px(x + 90.), px(72. + 320.)), Default::default());
    app.read_with(ui, |a, _| {
        let draft = a.play_draft.as_ref().unwrap();
        assert_eq!(draft.local_file.as_deref(), Some("Моя игра.exe"));
        assert!(!draft.picker && draft.active("-windowed"));
        assert_eq!(a.artwork_properties_game(), Some(0));
        assert!(a.rt.prefs.launch_settings.is_empty());
    });
    ui.simulate_click(point(px(x + 340.), px(72. + 406.)), Default::default());
    app.read_with(ui, |a, _| {
        let saved = a.rt.prefs.play_settings(&a.games[0].sources[0].target);
        assert_eq!(saved.extra, "-windowed");
        assert!(saved.mode.is_none() && a.popup == D::Sources(0));
        assert!(a.rt.starting.is_empty() && a.rt.playing.is_empty());
    });
}

#[cfg(test)]
#[gpui::test]
fn artwork_in_properties_requires_the_current_copy_and_a_closed_picker(
    cx: &mut gpui::TestAppContext,
) {
    let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
    app.update(cx, |a, cx| {
        a.games[0].owned = true;
        a.games[0].sources = vec![crate::model::Launch {
            target: Target::Steam(42),
            dir: r"D:\Games\Demo".into(),
            bytes: 42,
        }];
        a.popup = D::Sources(0);
        assert_eq!(a.artwork_properties_game(), Some(0));
        let scope = a.play_scope(0, 0).unwrap();
        a.edit_play(scope, Edit::Open, cx);
        assert_eq!(a.artwork_properties_game(), Some(0));
        a.play_draft.as_mut().unwrap().picker = true;
        assert_eq!(a.artwork_properties_game(), None);
        a.play_draft.as_mut().unwrap().picker = false;
        a.games[0].sources[0].dir = r"D:\Games\Other".into();
        assert_eq!(a.artwork_properties_game(), None);
    });
}
