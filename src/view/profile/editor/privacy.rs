use super::super::*;
use crate::profile::editor::privacy::{Action, Audience, Draft, Field, Phase, Settings, State};

const BLUE: u32 = 0x67c1f5;
const DIM: u32 = 0x8495a5;

fn title(field: Field) -> &'static str {
    match field {
        Field::Profile => "Мой профиль",
        Field::Games => "Данные об играх",
        Field::Playtime => "Время в играх",
        Field::Friends => "Список друзей",
        Field::Inventory => "Инвентарь",
        Field::Gifts => "Подарки Steam",
        Field::Comments => "Кто может комментировать",
    }
}

fn caption(field: Field, audience: Audience) -> &'static str {
    match audience {
        Audience::Everyone => "Все",
        Audience::Friends => "Друзья",
        Audience::Private if field == Field::Comments => "Никто",
        Audience::Private => "Только я",
    }
}

fn divider(w: f32, y: f32) -> Div {
    rect(0., y, w, 1.).bg(rgba(0xffffff16))
}

struct Controls<'a> {
    revision: u64,
    state: &'a State,
}

impl Controls<'_> {
    fn button(&self, d: Div, action: Action, enabled: bool, cx: &mut Cx) -> Button {
        let revision = self.revision;
        let stamp = self.state.stamp;
        let button = d.id(format!("privacy-{action:?}"));
        if !enabled {
            return button;
        }
        button
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0x67c1f536)))
            .active(|s| s.opacity(0.75))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.privacy_action(revision, stamp, action, cx);
            }))
    }

    fn command(
        &self,
        x: f32,
        y: f32,
        w: f32,
        text: &'static str,
        action: Action,
        cx: &mut Cx,
    ) -> Button {
        let primary = matches!(action, Action::Review | Action::Confirm | Action::Reload);
        let enabled = self.state.dirty() || matches!(action, Action::Reload | Action::Back);
        let d = rect(x, y, w, 40.)
            .rounded(px(7.))
            .bg(rgba(if primary { 0x2884bdde } else { 0xffffff14 }))
            .opacity(if enabled { 1. } else { 0.45 })
            .child(label(0., 20., w, text, 14., MED, WHITE).text_align(TextAlign::Center));
        self.button(d, action, enabled, cx)
    }

    fn setting(&self, w: f32, y: f32, field: Field, settings: Settings, cx: &mut Cx) -> (Div, f32) {
        let current = settings.visible(field);
        let limit = settings.limit(field);
        if field.toggle() {
            let hidden = current == Audience::Private;
            let text = if field == Field::Playtime {
                "Скрывать общее время в играх"
            } else {
                "Скрывать подарки в инвентаре"
            };
            let enabled = limit != Audience::Private;
            let check = rect(1., 8., 18., 18.)
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(if hidden { BLUE } else { DIM }))
                .when(hidden, |el| {
                    el.bg(rgb(BLUE))
                        .child(glyph(2., 8., "check", 12., 0x101822))
                });
            let row = rect(0., 0., w, 34.)
                .rounded(px(6.))
                .opacity(if enabled { 1. } else { 0.55 })
                .child(check)
                .child(label(29., 17., w - 30., text, 14., REG, SOFT));
            let next = if hidden { limit } else { Audience::Private };
            return (
                rect(0., y, w, 42.).child(self.button(
                    row,
                    Action::Choose(field, next),
                    enabled,
                    cx,
                )),
                42.,
            );
        }
        let stacked = w < 506.;
        let height = if stacked { 81. } else { 60. };
        let width = if stacked { w } else { 272. };
        let mut row = rect(0., y, w, height).child(divider(w, 0.)).child(label(
            0.,
            if stacked { 20. } else { 30. },
            if stacked { w } else { w - width - 8. },
            title(field),
            15.,
            MED,
            WHITE,
        ));
        let mut group = rect(w - width, if stacked { 37. } else { 11. }, width, 38.)
            .rounded(px(8.))
            .bg(rgba(0x00000048));
        let size = (width - 6.) / 3.;
        for (i, audience) in [Audience::Everyone, Audience::Friends, Audience::Private]
            .into_iter()
            .enumerate()
        {
            let active = current == audience;
            let allowed = audience <= limit;
            let option = rect(3. + i as f32 * size, 3., size, 32.)
                .rounded(px(6.))
                .when(active, |el| el.bg(rgba(0x67c1f52c)))
                .child(
                    label(
                        0.,
                        16.,
                        size,
                        caption(field, audience),
                        14.,
                        MED,
                        if active {
                            BLUE
                        } else if allowed {
                            SOFT
                        } else {
                            0x667380
                        },
                    )
                    .text_align(TextAlign::Center),
                );
            group = group.child(self.button(
                option,
                Action::Choose(field, audience),
                allowed && !active,
                cx,
            ));
        }
        row = row.child(group);
        (row, height)
    }

    fn review(&self, w: f32, draft: Draft, cx: &mut Cx) -> (Div, f32) {
        let owner = self.state.owner();
        let account = owner.map_or_else(
            || "Деморежим · изменения не отправляются".to_string(),
            |id| format!("Аккаунт Steam · {id}"),
        );
        let col = (w * 0.225).min(135.);
        let left = w - 2. * col;
        let mut y = 93.;
        let mut content = rect(0., 0., w, y + 7. * 40. + 70.)
            .child(label(
                0.,
                14.,
                w,
                "Проверьте настройки доступа",
                18.,
                BOLD,
                WHITE,
            ))
            .child(label(0., 41., w, account, 14., REG, SOFT))
            .child(label(0., 74., left, "Раздел", 13., REG, MUTED))
            .child(label(left, 74., col, "Сейчас", 13., REG, MUTED).text_align(TextAlign::Right))
            .child(
                label(left + col, 74., col, "После", 13., REG, MUTED).text_align(TextAlign::Right),
            );
        for field in Field::ALL {
            let before = draft.before.visible(field);
            let after = draft.after.visible(field);
            let color = if before == after { SOFT } else { BLUE };
            let text = if field == Field::Comments {
                "Комментарии"
            } else {
                title(field)
            };
            content = content
                .child(divider(w, y))
                .child(label(0., y + 20., left, text, 14., MED, WHITE))
                .child(
                    label(left, y + 20., col, caption(field, before), 14., REG, MUTED)
                        .text_align(TextAlign::Right),
                )
                .child(
                    label(
                        left + col,
                        y + 20.,
                        col,
                        caption(field, after),
                        14.,
                        MED,
                        color,
                    )
                    .text_align(TextAlign::Right),
                );
            y += 40.;
        }
        y += 22.;
        if self.state.saving() {
            content = content.child(label(
                0.,
                y + 20.,
                w,
                "Сохраняем и проверяем настройки в Steam…",
                14.,
                MED,
                BLUE,
            ));
        } else {
            let b = ((w - 10.) / 2.).min(172.);
            if owner.is_some() {
                content = content.child(self.command(
                    w - 2. * b - 10.,
                    y,
                    b,
                    "Сохранить в Steam",
                    Action::Confirm,
                    cx,
                ));
            }
            content = content.child(self.command(w - b, y, b, "Назад", Action::Back, cx));
        }
        (content, y + 40.)
    }
}

impl Launcher {
    pub(super) fn privacy_panel(&self, w: f32, cx: &mut Cx) -> (Div, f32) {
        let state = &self.rt.decorations.editor.privacy;
        let ui = Controls {
            revision: self.editor_revision(),
            state,
        };
        if state.phase == Phase::Loading {
            return (
                rect(0., 0., w, 50.).child(label(
                    0.,
                    21.,
                    w,
                    "Загружаем настройки Steam…",
                    15.,
                    MED,
                    SOFT,
                )),
                50.,
            );
        }
        if let Some(error) = state.error {
            let text = if state.dirty() {
                "Сбросить и обновить"
            } else {
                "Повторить"
            };
            let mut d = rect(0., 0., w, 108.)
                .child(
                    rect(0., 0., w, 60.)
                        .text_size(px(14.))
                        .line_height(px(19.))
                        .text_color(rgb(SOFT))
                        .child(error.message()),
                )
                .child(ui.command(0., 68., 175., text, Action::Reload, cx));
            if state.dirty() {
                d = d.child(ui.command(185., 68., 120., "Назад", Action::Back, cx));
            }
            return (d, 108.);
        }
        let Some(draft) = state.draft else {
            return (rect(0., 0., w, 0.), 0.);
        };
        if matches!(state.phase, Phase::Review | Phase::Saving) {
            return ui.review(w, draft, cx);
        }
        let intro = if draft.after.visible(Field::Profile) == Audience::Everyone {
            "Имя и аватар всегда видны всем."
        } else {
            "Профиль ограничивает доступ к разделам."
        };
        let mut y = 42.;
        let mut panel = div()
            .absolute()
            .left_0()
            .top_0()
            .w(px(w))
            .child(label(0., 15., w, intro, 14., REG, SOFT));
        for field in Field::ALL {
            let (row, height) = ui.setting(w, y, field, draft.after, cx);
            panel = panel.child(row);
            y += height;
        }
        let (note, color) = if state.saved {
            ("Настройки сохранены в Steam", GREEN)
        } else if state.owner().is_none() {
            ("Деморежим · без сохранения в Steam", BLUE)
        } else {
            ("Доступ к публикациям задаётся отдельно.", MUTED)
        };
        panel = panel
            .child(divider(w, y))
            .child(label(0., y + 21., w, note, 13., REG, color));
        y += 48.;
        let b = ((w - 10.) / 2.).min(155.);
        panel = panel
            .child(ui.command(w - 2. * b - 10., y, b, "Сбросить", Action::Reset, cx))
            .child(ui.command(w - b, y, b, "Проверить", Action::Review, cx));
        (panel.h(px(y + 40.)), y + 40.)
    }
}
