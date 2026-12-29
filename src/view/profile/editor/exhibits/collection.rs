use super::*;

const GAP: f32 = 7.;

pub(super) struct Grid<'a> {
    slots: &'a [u32],
    width: f32,
    cols: usize,
    cell: f32,
    banner: f32,
}

impl<'a> Grid<'a> {
    pub(super) fn new(slots: &'a [u32], width: f32) -> Self {
        let cols = if width >= 500. { 4 } else { 2 };
        let cell = (width + GAP) / cols as f32 - GAP;
        Self {
            slots,
            width,
            cols,
            cell,
            banner: (cell * 0.47).round(),
        }
    }

    pub(super) fn height(&self) -> f32 {
        (self.banner + 30. + GAP) * self.slots.len().div_ceil(self.cols) as f32 - GAP
    }

    pub(super) fn render(
        &self,
        k: Key,
        s: &State,
        row: Option<&Showcase>,
        allowed: &dyn Fn(u32, &str) -> bool,
        cx: &mut Cx,
    ) -> Div {
        let mut group = rect(12., 52., self.width, self.height());
        for (i, &app) in self.slots.iter().enumerate() {
            let x = (self.cell + GAP) * (i % self.cols) as f32;
            let y = (self.banner + 30. + GAP) * (i / self.cols) as f32;
            let open = s.games.as_ref().is_some_and(|p| p.key == k && p.slot == i);
            let changed = s.slot_changed(k, i);
            let mut slot = rect(x, y, self.cell, self.banner + 30.)
                .bg(rgba(if open { 0x204965ff } else { 0xffffff0a }))
                .rounded(px(5.))
                .overflow_hidden();
            let original = row.and_then(|r| r.items.iter().find(|g| g.app == app));
            let name = s
                .game_selection(k, i)
                .map(|g| g.name.as_str())
                .or_else(|| original.map(|g| g.title.as_str()))
                .unwrap_or_default();
            if app == 0 {
                let more = s.phase == Phase::Ready;
                let caption = if changed && !more {
                    "Будет очищено"
                } else if more {
                    "Добавить"
                } else {
                    "Не выбрано"
                };
                slot = slot
                    .child(
                        rect(4., 4., self.cell - 8., self.banner + 22.)
                            .rounded(px(4.))
                            .border_1()
                            .border_color(rgba(0xffffff21)),
                    )
                    .child(
                        label(
                            6.,
                            (self.banner + 30.) / 2. + if more { 12. } else { 0. },
                            self.cell - 12.,
                            caption,
                            13.,
                            MED,
                            SOFT,
                        )
                        .text_align(TextAlign::Center),
                    );
                if more {
                    slot = slot.child(glyph(
                        (self.cell - 18.) / 2.,
                        self.banner / 2.,
                        "plus",
                        18.,
                        BLUE,
                    ));
                }
            } else if allowed(app, name) {
                if let Some(img) = original
                    .and_then(|g| thumbnail(g, self.cell, self.banner))
                    .or_else(|| favorite::banner(app, self.cell, self.banner))
                {
                    slot = slot.child(img);
                }
                let title = if name.is_empty() {
                    format!("Steam · {app}")
                } else {
                    name.to_string()
                };
                slot = slot.child(label(
                    8.,
                    self.banner + 15.,
                    self.cell - 16.,
                    title,
                    13.,
                    MED,
                    WHITE,
                ));
            } else {
                slot = slot.child(
                    label(
                        4.,
                        (self.banner + 30.) / 2.,
                        self.cell - 8.,
                        "Игра скрыта",
                        13.,
                        REG,
                        SOFT,
                    )
                    .text_align(TextAlign::Center),
                );
            }
            slot = slot.child(
                rect(6., 6., 22., 20.)
                    .rounded(px(4.))
                    .bg(rgba(0x000000b5))
                    .child(
                        label(0., 10., 22., (i + 1).to_string(), 12., MED, WHITE)
                            .text_align(TextAlign::Center),
                    ),
            );
            if open || changed {
                slot = slot.child(
                    rect(0., 0., self.cell, self.banner + 30.)
                        .rounded(px(5.))
                        .border_2()
                        .border_color(rgb(BLUE)),
                );
                if changed {
                    slot = slot.child(
                        rect(self.cell - 26., 6., 20., 20.)
                            .rounded_full()
                            .bg(rgb(0x125079))
                            .child(glyph(3., 10., "check", 14., WHITE)),
                    );
                }
            }
            group = if s.phase == Phase::Ready {
                group.child(control(
                    slot,
                    format!("collection-{}-{i}", k.1),
                    Action::Games(k, i),
                    s,
                    cx,
                ))
            } else {
                group.child(slot)
            };
        }
        group
    }
}

pub(super) fn confirmations(
    s: &State,
    w: f32,
    allowed: &dyn Fn(u32, &str) -> bool,
    cx: &mut Cx,
) -> Option<(Div, f32)> {
    use crate::profile::editor::exhibits::Step;
    let per_slot = s.steps.iter().any(|v| matches!(v, Step::Slot { .. }));
    let form_slots = s.form_slots();
    if !per_slot && form_slots.is_empty() {
        return None;
    }
    let reconcile = s.phase == Phase::Reconcile;
    let mut panel = rect(0., 0., w, 0.).rounded(px(6.)).bg(rgba(0x101822ed));
    let count = s.steps.len();
    let helper = if reconcile && per_slot {
        "Часть изменений могла сохраниться. DASH сверит данные со Steam, прежде чем вернуть исходные места в черновик."
    } else if reconcile {
        "Загрузите витрины из Steam, чтобы проверить изменения."
    } else if count > 1 {
        "Steam сохраняет изменения по очереди. При обрыве связи в профиле могут остаться пустые места."
    } else if per_slot {
        "Проверьте выбранное место и игру перед сохранением."
    } else {
        "Эти места сохранятся вместе с настройками витрин."
    };
    let n = lines(helper, w - 24., 14., REG, cx).max(1);
    panel = panel.child(
        paragraph(helper, w - 24., 14., 20., n, SOFT)
            .left(px(12.))
            .top(px(10.)),
    );
    let mut y = 18. + n as f32 * 20.;
    let confirmed = s.confirmed();
    let name = |k, id| {
        if id == 0 {
            return "Пусто".to_string();
        }
        let title = s.collection_title(k, id).unwrap_or_default();
        if !allowed(id, title) {
            "Игра скрыта".to_string()
        } else if title.is_empty() {
            format!("Steam · {id}")
        } else {
            title.to_owned()
        }
    };
    let rows = s.steps.iter().enumerate().flat_map(|(i, step)| {
        let items = if *step == Step::Form && !form_slots.is_empty() {
            form_slots.as_slice()
        } else {
            std::slice::from_ref(step)
        };
        items.iter().map(move |item| (i, *item))
    });
    for (i, step) in rows {
        let (status, color) = if !reconcile {
            (format!("Шаг {} из {count}", i + 1), BLUE)
        } else if i < confirmed {
            ("Сохранено".into(), 0x91cf78)
        } else if i == confirmed {
            ("Не подтверждено".into(), 0xf4c26c)
        } else {
            ("Не отправлено".into(), SOFT)
        };
        let (place, text) = match step {
            Step::Form => (
                "Витрины".to_string(),
                "Порядок и настройки витрин".to_string(),
            ),
            Step::Slot {
                key,
                slot,
                before,
                after,
            } => {
                let position = s.draft.order.iter().position(|k| *k == key).unwrap_or(0) + 1;
                let target = if after == 0 && s.draft.selected_app(key, slot) != Some(0) {
                    "Временно пусто".to_string()
                } else {
                    name(key, after)
                };
                (
                    format!("Витрина {position}  ·  Место {}", slot + 1),
                    format!("{}  →  {target}", name(key, before)),
                )
            }
        };
        let line_count = lines(&text, w - 38., 14., REG, cx).clamp(1, 4);
        let height = 29. + 20. * line_count as f32;
        let row = rect(10., y, w - 20., height)
            .bg(rgba(0xffffff0a))
            .rounded(px(4.))
            .child(label(9., 13., w - 165., place, 12., MED, SOFT))
            .child(label(w - 163., 13., 134., status, 12., MED, color).text_align(TextAlign::Right))
            .child(
                paragraph(&text, w - 38., 14., 20., line_count, WHITE)
                    .left(px(9.))
                    .top(px(23.)),
            );
        panel = panel.child(row);
        y += height + 4.;
    }
    if reconcile && per_slot && !s.demo {
        panel = panel.child(button(
            10.,
            y + 4.,
            (w - 20.).min(280.),
            "Вернуть места в черновик",
            Action::RestoreDraft,
            s,
            cx,
        ));
        y += 46.;
    }
    let h = y + 6.;
    Some((panel.h(px(h)), h))
}
