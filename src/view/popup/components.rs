//! Epic's installation and component changes. Only the optional rows scroll.
//! The final size includes reusable files. The space check does not.
use super::*;
use crate::install::{components::Action, Components};
use crate::library::downloads::bytes;

const ROW: f32 = 49.;
const BASE_Y: f32 = 104.;
const LIST_Y: f32 = BASE_Y + 92.;
const FOOT: f32 = 153.;
const NOTICE_H: f32 = 46.;
const WARN: u32 = 0xffac98;

impl Components {
    // Both pickers use the same wording and the same verified record flag.
    pub(crate) const RECORD_NOTICE: &'static str =
        "DASH запомнит этот состав для следующих обновлений.\nВ Epic Games выбор компонентов останется прежним.";
    pub(crate) const RECORD_CONFIRM: &'static str = "Применить в DASH";

    pub(crate) const VERIFY_NOTICE: &'static str =
        "Сначала проверьте файлы игры. При необходимости\nDASH докачает недостающие файлы. После проверки\nснова откройте «Компоненты».";
}

fn footer(uses_epic_record: bool) -> f32 {
    FOOT + if uses_epic_record { NOTICE_H } else { 0. }
}

fn layout_height(h: f32, count: usize, foot: f32) -> f32 {
    if count == 0 {
        return BASE_Y + 54. + foot;
    }
    // Keep an extra sliver of the next row visible on short displays.
    let fixed = LIST_Y + foot;
    let available = (h - fixed - 40.).max(ROW);
    let visible = ((available - 13.) / ROW).floor() * ROW + 13.;
    fixed + (count as f32 * ROW).min(visible.max(ROW))
}

fn command(ticket: u64, action: Action) -> A {
    A::Ui(Cmd::Components(ticket, action))
}

fn can_apply(data: &Components, free: u64) -> bool {
    data.valid() && data.required() <= free
}

#[derive(Clone)]
struct ChangeHint {
    enabled: bool,
    delta: u64,
    linked: Option<String>,
}

impl Render for ChangeHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text = match (self.enabled, self.delta) {
            (_, 0) => "Размер установки не изменится".to_owned(),
            (true, n) => format!("При отключении потребуется на {} меньше", bytes(n)),
            (false, n) => format!("При включении потребуется ещё {}", bytes(n)),
        };
        div()
            .max_w(px(308.))
            .p(px(12.))
            .bg(rgb(BG))
            .shadow_lg()
            .rounded(px(11.))
            .text_size(px(14.))
            .line_height(px(19.))
            .text_color(rgb(WHITE))
            .child(text)
            .when_some(self.linked.as_ref(), |d, part| {
                let also = if self.enabled {
                    "отключится"
                } else {
                    "включится"
                };
                d.child(
                    div()
                        .mt(px(6.))
                        .text_color(rgb(SOFT))
                        .child(format!("Также {also} «{part}»")),
                )
            })
    }
}

fn options(data: &Components, ticket: u64, game: usize, bottom: f32, cx: &mut Cx) -> Div {
    let count = data.tags().len();
    let selected = (0..count).filter(|&n| data.enabled(n)).count();
    let all = selected == count;
    let mut list = div()
        .id(format!("epic-parts-{game}"))
        .absolute()
        .top(px(42.))
        .w(px(INNER))
        .h(px(bottom - LIST_Y))
        .overflow_y_scroll();
    for n in 0..count {
        let on = data.enabled(n);
        let mut check = rect(14., 12., 19., 19.).rounded(px(6.));
        check = if on {
            check.bg(rgb(WHITE)).child(glyph(2., 9.5, "check", 15., BG))
        } else {
            check.border_1().border_color(rgb(ACCENT))
        };
        // A shared file may already be included through another component.
        // Show the actual disk change for this action, never a sum of tags.
        let hint = ChangeHint {
            enabled: on,
            delta: data.delta(n),
            linked: data.linked(n).map(str::to_owned),
        };
        let delta = match hint.delta {
            0 => "В составе".to_owned(),
            size => format!("{} {}", if on { "-" } else { "+" }, bytes(size)),
        };
        let row = div()
            .relative()
            .w(px(INNER))
            .h(px(ROW - 6.))
            .mb(px(6.))
            .rounded(px(10.))
            .bg(rgb(if on { 0x383838 } else { 0x2d2d2d }))
            .child(check)
            .child(label(
                46.,
                21.,
                INNER - if hint.linked.is_some() { 195. } else { 172. },
                data.label(n).to_owned(),
                15.,
                MED,
                if on { WHITE } else { SOFT },
            ))
            .when(hint.linked.is_some(), |d| {
                d.child(glyph(INNER - 144., 21., "info", 15., SOFT))
            })
            .child(
                label(INNER - 126., 21., 112., delta, 13., REG, SOFT).text_align(TextAlign::Right),
            );
        list = list.child(
            click(
                format!("epic-part-{ticket}-{n}"),
                row,
                command(ticket, Action::Toggle(n)),
                cx,
            )
            .hover(|s| s.bg(rgb(0x444444)))
            .tooltip(move |_, cx| cx.new(|_| hint.clone()).into()),
        );
    }
    rect(28., LIST_Y - 42., INNER, bottom - LIST_Y + 42.)
        .child(label(
            0.,
            18.,
            INNER - 165.,
            format!("Дополнительно   ·   {selected} из {count}"),
            14.,
            MED,
            SOFT,
        ))
        .child(
            click(
                "epic-all",
                rect(INNER - 157., 2., 157., 32.)
                    .rounded(px(9.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(font(
                        if all {
                            "Только основное"
                        } else {
                            "Выбрать всё"
                        },
                        14.,
                        MED,
                        WHITE,
                    )),
                command(ticket, Action::All(!all)),
                cx,
            )
            .hover(|s| s.bg(rgb(HOVER))),
        )
        .child(list)
}

fn size_summary(data: &Components, free: u64, disk: char, y: f32) -> Div {
    let size = data.bytes();
    let full = data.full();
    let installed = data.installed_bytes();
    let required = data.required();
    let (note, color) = if installed.is_some() && !data.changed() {
        (
            format!(
                "Отмечены установленные компоненты   ·   Свободно {}",
                bytes(free)
            ),
            SOFT,
        )
    } else if let Some(reason) = data.error() {
        (reason.to_owned(), WARN)
    } else if required > free {
        (
            format!("На диске {disk} не хватает {}", bytes(required - free)),
            WARN,
        )
    } else if let Some(download) = data.download_bytes() {
        let extra = if installed.is_some() {
            format!("Нужно на {disk} {}   ·   ", bytes(required))
        } else {
            String::new()
        };
        (
            format!(
                "Скачать ≈ {}   ·   {extra}Свободно {}",
                bytes(download),
                bytes(free)
            ),
            SOFT,
        )
    } else if installed.is_some() {
        (
            format!(
                "Потребуется ≈ {} на диске {disk}   ·   Свободно {}",
                bytes(required),
                bytes(free)
            ),
            SOFT,
        )
    } else {
        (
            format!("Свободно на диске {disk}   ·   {}", bytes(free)),
            SOFT,
        )
    };
    let (before, after) = if let Some(current) = installed {
        (
            format!("Сейчас   {}", bytes(current)),
            format!("После   {}", bytes(size)),
        )
    } else if size < full {
        (
            "Размер на диске".to_owned(),
            format!("{} из {}", bytes(size), bytes(full)),
        )
    } else {
        ("Размер на диске".to_owned(), bytes(size))
    };
    let ratio = size.min(full) as f64 / full.max(1) as f64;
    let bar = rect(0., 37., INNER, 5.)
        .rounded_full()
        .bg(rgb(0x444444))
        .child(
            rect(0., 0., INNER * ratio as f32, 5.)
                .rounded_full()
                .bg(rgb(if required > free { WARN } else { 0x91c3ef })),
        );
    rect(28., y, INNER, 79.)
        .child(label(0., 17., INNER * 0.45, before, 15., MED, WHITE))
        .child(
            label(INNER * 0.45, 17., INNER * 0.55, after, 15., BOLD, WHITE)
                .text_align(TextAlign::Right),
        )
        .child(bar)
        .child(label(0., 61., INNER, note, 14., REG, color))
}

impl Launcher {
    pub(super) fn components_height(&self, i: usize, h: f32) -> f32 {
        let Some(plan) = self.install_plan(i) else {
            return 222.;
        };
        match plan.data.as_ref() {
            Some(Ok(data)) => layout_height(h, data.tags().len(), footer(data.uses_epic_record())),
            Some(Err(_)) => 269.,
            None => 294.,
        }
    }

    pub(super) fn components_panel(&self, mut d: Div, i: usize, h: f32, cx: &mut Cx) -> Div {
        let Some(plan) = self.install_plan(i) else {
            return d
                .child(line(
                    108.,
                    "Состав установки устарел. Выберите игру заново.",
                ))
                .child(primary(h - 71., "Закрыть", A::Dismiss, cx));
        };
        d = d.child(glyph(28., 78., "epic", 17., SOFT)).child(label(
            54.,
            78.,
            INNER - 26.,
            self.games[i].title.clone(),
            15.,
            MED,
            SOFT,
        ));
        let ticket = plan.ticket;
        let Some(result) = &plan.data else {
            let (title, cancel) = if plan.change {
                ("К свойствам", command(ticket, Action::Disk))
            } else {
                ("Отменить", A::Dismiss)
            };
            return d
                .child(line(108., "Получаем список компонентов из Epic Games…"))
                .child(self.loading_rows(28., 129., INNER, 1))
                .child(primary(h - 71., title, cancel, cx));
        };
        let y = h - 71.;
        let changed = result.as_ref().is_ok_and(|data| {
            if plan.change {
                data.changed()
            } else {
                (0..data.tags().len()).any(|n| !data.enabled(n))
            }
        });
        let back = if plan.change {
            "К свойствам"
        } else {
            "Сменить диск"
        };
        let change = rect(28., y, 168., 46.)
            .rounded(px(12.))
            .bg(rgb(0x313131))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(font(back, 14., MED, WHITE))
            .when(changed, |d| {
                d.child(font("Выбор сбросится", 12., REG, SOFT))
            });
        let change = click(
            format!("epic-disk-{ticket}"),
            change,
            command(ticket, Action::Disk),
            cx,
        )
        .hover(|s| s.bg(rgb(0x414141)));
        d = d.child(change);
        let (action, text, enabled) = match result {
            Err(message) => {
                let verify = plan.needs_verification();
                d = d.child(
                    product_page::paragraph(
                        if verify {
                            Components::VERIFY_NOTICE
                        } else {
                            message
                        },
                        INNER,
                        15.,
                        21.,
                        4,
                        WARN,
                    )
                    .left(px(28.))
                    .top(px(103.)),
                );
                if verify {
                    (Action::Verify, "Проверить файлы", true)
                } else {
                    (Action::Retry, "Повторить", true)
                }
            }
            Ok(data) => {
                d = d.child(
                    rect(28., BASE_Y, INNER, 46.)
                        .rounded(px(10.))
                        .bg(rgb(PANEL))
                        .child(glyph(15., 23., "lock", 17., MUTED))
                        .child(label(
                            46.,
                            23.,
                            INNER - 180.,
                            "Основные файлы",
                            15.,
                            MED,
                            WHITE,
                        ))
                        .child(
                            label(INNER - 131., 23., 117., bytes(data.base()), 14., MED, SOFT)
                                .text_align(TextAlign::Right),
                        ),
                );
                let record = data.uses_epic_record();
                let bottom = h - footer(record);
                if !data.tags().is_empty() {
                    d = d.child(options(data, ticket, i, bottom, cx));
                }
                d = d.child(size_summary(data, plan.free, plan.disk, bottom));
                if record {
                    d = d.child(
                        product_page::paragraph(
                            Components::RECORD_NOTICE,
                            INNER,
                            14.,
                            19.,
                            2,
                            0x9fceff,
                        )
                        .left(px(28.))
                        .top(px(bottom + 78.)),
                    );
                }
                (
                    Action::Confirm,
                    if record {
                        Components::RECORD_CONFIRM
                    } else if plan.change {
                        "Применить"
                    } else {
                        "Установить"
                    },
                    can_apply(data, plan.free),
                )
            }
        };
        let cta = rect(208., y, INNER - 180., 46.)
            .rounded(px(12.))
            .bg(rgb(if enabled { WHITE } else { PANEL }))
            .flex()
            .items_center()
            .justify_center()
            .child(font(text, 16., BOLD, if enabled { BG } else { MUTED }));
        if enabled {
            d.child(
                click(
                    format!("epic-submit-{ticket}"),
                    cta,
                    command(ticket, action),
                    cx,
                )
                .hover(|s| s.bg(rgb(0xdddddd))),
            )
        } else {
            d.child(cta.border_1().border_color(rgb(EDGE)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[gpui::test]
    fn epic_record_notice_and_verification_route_fit_the_picker(cx: &mut gpui::TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |_, cx| {
            assert_eq!(
                product_page::lines(Components::RECORD_NOTICE, INNER, 14., REG, cx),
                2
            );
            assert_eq!(
                product_page::lines(Components::RECORD_CONFIRM, INNER - 180., 16., BOLD, cx),
                1
            );
            let help = Components::VERIFY_NOTICE;
            assert!(help.contains("докачает") && help.contains("снова откройте «Компоненты»"));
            assert!(product_page::lines(help, INNER, 15., REG, cx) <= 4);
        });
    }

    #[gpui::test]
    fn component_clicks_update_the_current_plan_in_both_window_sizes(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.motion = false;
            a.snapshot = None;
            a.preview_components(0, "epic-components");
            a
        });
        for (w, h) in [(920., 600.), (1440., 900.)] {
            ui.simulate_resize(gpui::size(px(w), px(h)));
            ui.run_until_parked();
            let top = app.read_with(ui, |a, _| (h - a.components_height(0, h)) / 2.);
            let pos = |x, y| gpui::point(px((w - W) / 2. + x), px(top + y));
            let sizes = |a: &Launcher| {
                let plan = a.install_plan(0).unwrap();
                let parts = plan.data.as_ref().unwrap().as_ref().unwrap();
                (parts.bytes(), parts.base(), parts.full())
            };
            let bulk = pos(W - 90., LIST_Y - 24.);
            ui.simulate_click(bulk, Default::default());
            let (now, base, full) = app.read_with(ui, |a, _| sizes(a));
            assert_eq!(now, base);
            ui.simulate_click(pos(50., LIST_Y + 20.), Default::default());
            let changed = app.read_with(ui, |a, _| sizes(a).0);
            assert!(base < changed && changed < full);
            ui.simulate_click(bulk, Default::default());
            assert_eq!(app.read_with(ui, |a, _| sizes(a).0), full);
        }
    }

    #[::core::prelude::v1::test]
    fn component_list_keeps_space_for_actions_at_minimum_window_size() {
        for (h, foot) in [600., 720., 1080.]
            .into_iter()
            .flat_map(|h| [FOOT, footer(true)].map(|foot| (h, foot)))
        {
            for count in [0, 1, 4, 6, 10, 500] {
                let height = layout_height(h, count, foot);
                assert!(height <= h - 40.);
                assert!(height - foot >= BASE_Y + 46.);
                if count > 0 {
                    let list = height - foot - LIST_Y;
                    assert!(list >= ROW && list <= count as f32 * ROW);
                }
            }
        }
    }

    #[gpui::test]
    fn existing_epic_copy_keeps_its_size_and_returns_to_properties(cx: &mut gpui::TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.motion = false;
            a.snapshot = None;
            a.preview_components(0, "epic-components-change");
            a
        });
        for (w, h) in [(920., 600.), (1440., 900.)] {
            ui.simulate_resize(gpui::size(px(w), px(h)));
            ui.run_until_parked();
            let (top, original) = app.read_with(ui, |a, _| {
                let plan = a.install_plan(0).unwrap();
                let parts = plan.data.as_ref().unwrap().as_ref().unwrap();
                assert!(plan.change && !parts.changed() && !can_apply(parts, u64::MAX));
                (
                    (h - a.components_height(0, h)) / 2.,
                    parts.installed_bytes().unwrap(),
                )
            });
            let first = gpui::point(px((w - W) / 2. + 50.), px(top + LIST_Y + 20.));
            ui.simulate_click(first, Default::default());
            app.read_with(ui, |a, _| {
                let plan = a.install_plan(0).unwrap();
                let parts = plan.data.as_ref().unwrap().as_ref().unwrap();
                assert_eq!(parts.installed_bytes(), Some(original));
                assert!(parts.changed() && parts.bytes() > original);
                let needed = parts.required();
                assert!(needed > 0 && needed < parts.bytes());
                assert!(can_apply(parts, needed) && !can_apply(parts, needed - 1));
            });
            ui.simulate_click(first, Default::default());
            app.read_with(ui, |a, _| {
                let plan = a.install_plan(0).unwrap();
                let parts = plan.data.as_ref().unwrap().as_ref().unwrap();
                assert_eq!(parts.bytes(), original);
                assert!(!can_apply(parts, plan.free));
            });
            if w > 920. {
                let back = gpui::point(px((w - W) / 2. + 112.), px(h - top - 48.));
                ui.simulate_click(back, Default::default());
                assert!(app.read_with(ui, |a, _| a.popup == D::Sources(0)));
            }
        }
    }
}
