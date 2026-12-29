use super::keyboard::COLUMNS;
use super::*;
use crate::controls::Hints;
use crate::view::pad_cap;
use layout::{column, row, small, title, BORDER, SOFT, SURFACE};

fn hints(guide: Hints, narrow: bool, pairs: &[(Button, &str)]) -> Div {
    row()
        .justify_center()
        .gap(px(if narrow { 7. } else { 14. }))
        .children(pairs.iter().map(|&(key, label)| {
            row()
                .gap(px(4.))
                .child(pad_cap(key, guide, if narrow { 0.52 } else { 0.64 }, false))
                .child(title(
                    label.to_owned(),
                    if narrow { 11.5 } else { 13. },
                    SOFT,
                ))
        }))
}

impl Panel {
    pub(in crate::overlay) fn prepare_pad(&mut self, w: &Window, cx: &mut Context<Self>) {
        #[cfg(feature = "previews")]
        if !self.pad.previewed && self.owner.read(cx).demo {
            self.pad.previewed = true;
            if let Ok(mode) = std::env::var("DASH_PREVIEW_PAD") {
                self.pad.visible = true;
                self.pad.sony = mode == "ps";
                self.pad.mouse = Some(w.mouse_position());
                match mode.as_str() {
                    "keyboard" => self.open_keyboard(cx),
                    "menu" => self.pad_actions(true, cx),
                    _ => self.pad_select_first(w, cx),
                }
            }
        }
        let _ = (w, cx);
        if self.pad.keyboard.open() && self.pad_editor().is_none() {
            self.pad.keyboard.close();
        }
        if let Some(menu) = &mut self.pad.menu {
            // Held buttons and two edges dispatched before a frame cannot
            // accidentally accept an action the player has not seen yet.
            menu.shown = true;
        }
    }

    fn pad_labels(&self, app: &Launcher) -> (&'static str, &'static str) {
        if app.incoming_alert().is_some() {
            return ("Звонок", "");
        }
        match self.pad_window() {
            Some(Win::Friends) if self.chat.dialog.is_some() => {
                let d = self.chat.dialog.as_ref().unwrap();
                if d.call_prompt.is_some() || !d.invite.can_check() {
                    ("Выбрать", "")
                } else if !d.draft.editor.text.trim().is_empty() {
                    ("Писать", "Отправка")
                } else {
                    ("Писать", "")
                }
            }
            Some(Win::Friends) => ("Чат", "Поиск"),
            Some(Win::Awards) if self.achievements.reading() => ("", ""),
            Some(Win::Awards) => ("Открыть", "Поиск"),
            Some(Win::Photos) => ("Открыть", "Снимок"),
            Some(Win::Guides) if self.reading.error.is_some() => ("Повторить", ""),
            Some(Win::Guides) if self.reading.image.is_some() => ("Масштаб", ""),
            Some(Win::Guides) if self.reading.article.is_some() => ("Рисунок", "Разделы"),
            Some(Win::Guides) => ("Читать", "Язык"),
            Some(Win::Time) => ("Таймер", "Секундомер"),
            Some(Win::Notes) if !self.notes.editor.text.trim().is_empty() => {
                ("Писать", "Сохранить")
            }
            Some(Win::Notes) => ("Писать", ""),
            Some(Win::Downloads) => ("Загрузки", ""),
            _ => ("Меню", ""),
        }
    }

    pub(in crate::overlay) fn pad_hints(&self, app: &Launcher, width: f32) -> Div {
        let guide = app.rt.prefs.controls.hints(false, self.pad.sony);
        if self.pad.moving.is_some() {
            return row().w_full().h(px(68.)).justify_center().child(
                row()
                    .gap(px(18.))
                    .px(px(20.))
                    .h(px(48.))
                    .rounded(px(15.))
                    .bg(rgb(SURFACE))
                    .child(title("Переместить окно стиком", 14., WHITE))
                    .child(hints(guide, false, &[(A, "Готово"), (B, "Отмена")])),
            );
        }
        let (primary, secondary) = self.pad_labels(app);
        let narrow = width < 870.;
        let mut keys = Vec::new();
        if !primary.is_empty() {
            keys.push((A, primary));
        }
        if !secondary.is_empty() {
            keys.push((X, secondary));
        }
        keys.push((Y, "Действия"));
        keys.push((B, "Назад"));
        let sections = row()
            .gap(px(7.))
            .justify_center()
            .child(pad_cap(LB, guide, if narrow { 0.51 } else { 0.62 }, false))
            .child(title(
                self.pad_window().map_or("Окна", Win::title),
                if narrow { 12. } else { 14. },
                WHITE,
            ))
            .child(pad_cap(RB, guide, if narrow { 0.51 } else { 0.62 }, false));
        let nav = hints(guide, narrow, &[(Back, "Меню"), (Start, "В игру")]);
        let local = hints(guide, narrow, &keys);
        row()
            .w_full()
            .flex_none()
            .justify_center()
            .debug_selector(|| "pad-hints".into())
            .h(px(if self.workspace.active { 68. } else { 53. }))
            .child(if width >= 700. {
                row()
                    .gap(px(if narrow { 15. } else { 30. }))
                    .px(px(20.))
                    .h(px(48.))
                    .rounded(px(15.))
                    .bg(rgba(0x171717fc))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(sections)
                    .child(local)
                    .child(nav)
            } else {
                column()
                    .items_center()
                    .gap(px(3.))
                    .child(local)
                    .child(row().gap(px(9.)).child(sections).child(nav))
            })
    }

    pub(in crate::overlay) fn pad_modal(&self, app: &Launcher, w: &Window) -> Option<Div> {
        if !self.pad.modal() {
            return None;
        }
        let guide = app.rt.prefs.controls.hints(false, self.pad.sony);
        let size = w.viewport_size();
        let width = f32::from(size.width);
        let height = f32::from(size.height);
        let narrow = width < 530. || height < 455.;
        let mut card = column()
            .p(px(if narrow { 10. } else { 18. }))
            .gap(px(if narrow { 6. } else { 11. }))
            .rounded(px(20.))
            .border_1()
            .border_color(rgb(0x464646))
            .bg(rgb(0x191919))
            .shadow_lg();
        if let Some(menu) = &self.pad.menu {
            let count = menu.items.len();
            let step = if narrow { 34. } else { 42. };
            let shown = (((height - 132.) / step).floor().clamp(2., 10.) as usize).min(count);
            let start = menu.selected.saturating_sub(shown / 2).min(count - shown);
            let mut rows = column().debug_selector(|| "pad-menu".into());
            for (i, (label, _)) in menu.items.iter().enumerate().skip(start).take(shown) {
                let selected = i == menu.selected;
                rows = rows.child(
                    row()
                        .h(px(step))
                        .px(px(10.))
                        .rounded(px(10.))
                        .when(selected, |d| d.bg(rgb(WHITE)))
                        .child(
                            title(
                                label.clone(),
                                if narrow { 14. } else { 15. },
                                if selected { BG } else { SOFT },
                            )
                            .flex_1()
                            .min_w_0(),
                        )
                        .when(selected, |d| d.child(pad_cap(A, guide, 0.6, true))),
                );
            }
            card = card
                .w(px((width - 28.).min(448.)))
                .child(
                    row()
                        .justify_between()
                        .gap(px(7.))
                        .child(title(menu.title, 17., WHITE))
                        .child(small(format!("{} / {}", menu.selected + 1, count))),
                )
                .when(self.workspace.confirm_exit.is_some(), |card| {
                    card.child(
                        div()
                            .text_size(px(14.))
                            .text_color(rgb(SOFT))
                            .child(workspace::EXIT_HELP),
                    )
                })
                .child(rows)
                .child(hints(guide, narrow, &[(A, "Выбрать"), (B, "Назад")]));
        } else {
            let (field, editor) = self.pad_editor()?;
            let k = &self.pad.keyboard;
            let grid: Vec<char> = k.letters().collect();
            let span = (width - 22.).min(658.);
            let gap = if narrow { 3. } else { 6. };
            let side = ((height - 162.) / 4.).clamp(25., 44.);
            let mut keys = column()
                .gap(px(gap))
                .debug_selector(|| "pad-keyboard".into());
            for (r, letters) in grid.chunks(COLUMNS).enumerate() {
                keys = keys.child(row().gap(px(gap)).children(letters.iter().enumerate().map(
                    |(i, c)| {
                        let active = k.index == r * COLUMNS + i;
                        row()
                            .justify_center()
                            .flex_1()
                            .min_w_0()
                            .h(px(side))
                            .rounded(px(if narrow { 6. } else { 10. }))
                            .bg(rgb(if active { WHITE } else { 0x303030 }))
                            .child(title(
                                c.to_string(),
                                if narrow { 15. } else { 19. },
                                if active { BG } else { WHITE },
                            ))
                    },
                )));
            }
            let language = if k.latin { "EN" } else { "РУС" };
            card = card
                .w(px(span))
                .child(
                    row()
                        .justify_between()
                        .child(title(field, 16., WHITE))
                        .child(small(format!(
                            "{} · {}",
                            language,
                            if k.upper { "АБВ" } else { "абв" }
                        ))),
                )
                .child(
                    div()
                        .h(px(38.))
                        .px(px(10.))
                        .bg(rgb(SURFACE))
                        .rounded(px(10.))
                        .child(editor.field("Введите текст…", true, 16.)),
                )
                .child(keys)
                .child(hints(
                    guide,
                    narrow,
                    &[(A, "Ввод"), (X, "Стереть"), (Y, "Пробел"), (B, "Готово")],
                ))
                .child(hints(
                    guide,
                    narrow,
                    &[(LB, "Язык"), (RB, "Регистр"), (LT, "←"), (RT, "→")],
                ));
        }
        Some(
            row()
                .absolute()
                .inset_0()
                .occlude()
                .justify_center()
                .bg(rgba(0x050505b8))
                .child(card),
        )
    }
}
