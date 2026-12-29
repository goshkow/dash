//! The chart covers all languages. Only the result count belongs to the current query.
use super::*;
use crate::reviews::history::Period;
use chrono::{DateTime, Datelike, Utc};
use gpui::{Animation, AnimationExt};

const DAY: u32 = 86_400;

fn date(stamp: u32) -> DateTime<Utc> {
    // Every u32 Unix timestamp falls in chrono's supported 1970–2106 interval.
    DateTime::from_timestamp(i64::from(stamp), 0).unwrap()
}

fn range((start, end): (u32, u32)) -> String {
    let first = date(start).format("%d.%m.%Y").to_string();
    if start / DAY == end / DAY {
        first
    } else {
        format!("{first} - {}", date(end).format("%d.%m.%Y"))
    }
}

fn tick(stamp: u32, days: u32) -> String {
    const MONTHS: [&str; 12] = [
        "янв", "фев", "мар", "апр", "май", "июн", "июл", "авг", "сен", "окт", "ноя", "дек",
    ];
    let d = date(stamp);
    let month = MONTHS[d.month0() as usize];
    if days > 150 {
        format!("{month} {}", d.year())
    } else {
        format!("{} {month}", d.day())
    }
}

struct Hint(Period, bool);

impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.0;
        div()
            .p(px(12.))
            .rounded(px(11.))
            .shadow_lg()
            .bg(rgb(HOVER))
            .child(font(
                format!("{}  ·  UTC", range((p.start, p.end))),
                13.,
                MED,
                WHITE,
            ))
            .child(
                row()
                    .my(px(6.))
                    .gap(px(8.))
                    .child(icon("thumb-up", 15., POSITIVE))
                    .child(font(count(p.up.into()), 14., MED, POSITIVE))
                    .child(icon("thumb-down", 15., NEGATIVE))
                    .child(font(count(p.down.into()), 14., MED, NEGATIVE)),
            )
            .child(font(
                if self.1 {
                    "Снять фильтр по дате"
                } else {
                    "Выбрать период"
                },
                13.,
                REG,
                SOFT,
            ))
    }
}

fn reveal(d: Div, id: &'static str, piece: Div, top: f32, app: &Launcher) -> Div {
    if app.motion && !app.demo {
        let animation =
            Animation::new(std::time::Duration::from_millis(180)).with_easing(motion::smooth);
        d.child(piece.with_animation(id, animation, move |v, t| {
            v.top(px(top + 5. * (1. - t))).opacity(t)
        }))
    } else {
        d.child(piece)
    }
}

fn plot(q: Query, points: &[Period], w: f32, h: f32, cx: &mut Cx) -> Div {
    let mut d = rect(18., 46., w, h + 26.);
    let start = points[0].start;
    let end = points[points.len() - 1].end;
    let days = (end - start) / DAY + 1;
    let ticks = ((w / 110.) as u32).max(2).min(days);
    for i in 0..ticks {
        let t = if ticks == 1 {
            0.5
        } else {
            i as f32 / (ticks - 1) as f32
        };
        let stamp = start + ((days - 1) as f32 * t).round() as u32 * DAY;
        d = d.child(
            label(
                (t * w - 38.).clamp(0., w - 76.),
                h + 15.,
                76.,
                tick(stamp, days),
                12.,
                MED,
                MUTED,
            )
            .when(i == ticks - 1 && ticks > 1, |v| v.text_right())
            .when(ticks == 1 || i > 0 && i < ticks - 1, |v| v.text_center()),
        );
    }

    // Both series share one scale. Give a genuinely one-sided history a visible baseline.
    let positive = points.iter().map(|p| p.up).max().unwrap_or(0) as f32;
    let negative = points.iter().map(|p| p.down).max().unwrap_or(0) as f32;
    let scale = (h - 7.) / (positive + negative).max(1.);
    let zero = 3. + (positive * scale).round();
    d = d.child(rect(0., zero, w, 1.).bg(rgb(0x505050)));
    // Use real UTC days on the horizontal axis so missing weeks remain empty.
    let day_x = |day: u32| (w * day as f32 / days as f32).round();
    for &p in points {
        let x = day_x((p.start - start) / DAY);
        let right = day_x((p.end - start) / DAY + 1);
        let width = (right - x).max(1.);
        let bar = (width - (width * 0.25).round().clamp(1., 5.)).clamp(1., 42.);
        let mut cell = rect(x, 0., width, h).rounded(px(3.));
        let dates = Some((p.start, p.end));
        let selected = q.dates == dates;
        if selected {
            cell = cell
                .bg(rgba(0xffffff21))
                .child(rect(0., h, width, 2.).rounded_full().bg(rgb(WHITE)));
        }
        for (n, up, tone) in [(p.up, true, POSITIVE), (p.down, false, NEGATIVE)] {
            if n == 0 {
                continue;
            }
            let size = (n as f32 * scale).round().max(2.);
            let y = if up { zero - size } else { zero + 1. };
            cell = cell.child(
                rect(((width - bar) * 0.5).floor(), y, bar, size)
                    .rounded(px(2.))
                    .bg(rgb(tone))
                    .opacity(if q.dates.is_some() && !selected {
                        0.48
                    } else {
                        1.
                    }),
            );
        }
        let next = Query {
            dates: if selected { None } else { dates },
            ..q
        };
        d = d.child(
            click(
                format!("review-period-{}", p.start),
                cell,
                do_review(Action::Filter(next)),
                cx,
            )
            .hover(|v| v.bg(rgba(0xffffff28)))
            .tooltip(move |_, cx| cx.new(|_| Hint(p, selected)).into()),
        );
    }
    d
}

// A launch spike can obscure years of recent reviews. Keep both series
// linear and on the same axis. Never split a Steam period to fit the year.
fn year_start(points: &[Period]) -> usize {
    let Some(last) = points.last() else {
        return 0;
    };
    let end = date(last.end);
    let Some(cutoff) = end.checked_sub_months(chrono::Months::new(12)) else {
        return 0;
    };
    let n = points.partition_point(|p| i64::from(p.end) <= cutoff.timestamp());
    if points.len() - n >= 2 {
        n
    } else {
        0
    }
}

fn chart(app: &Launcher, d: Div, w: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
    let f = &app.rt.reviews;
    let q = f.query;
    let h = if !f.chart {
        46.
    } else if w < 796. {
        132.
    } else {
        158.
    };
    let offset = f.history.as_deref().map(year_start).unwrap_or_default();
    let selector = f.chart && offset > 0;
    let available = if selector { w - 186. } else { w };
    let mut title = rect(6., 5., available - 12., 36.)
        .rounded(px(9.))
        .flex()
        .items_center()
        .px(px(12.))
        .gap(px(9.))
        .child(icon("stats", 17., SOFT))
        .child(font(
            if available < 675. {
                "Динамика"
            } else {
                "Динамика отзывов"
            },
            15.,
            MED,
            WHITE,
        ))
        .child(icon_for_fold(f.chart))
        .child(div().flex_1())
        .child(font("Все языки", 13., REG, MUTED));
    if f.chart && available >= 562. {
        for (name, tone) in [("Положительные", POSITIVE), ("Отрицательные", NEGATIVE)]
        {
            title = title
                .child(div().ml(px(10.)).size(px(8.)).rounded_full().bg(rgb(tone)))
                .child(font(name, 13., REG, SOFT));
        }
    }
    let mut panel = panel(0., y, w, h, 14.).child(
        click("review-chart", title, do_review(Action::Chart(q)), cx).hover(|v| v.bg(rgb(HOVER))),
    );
    if f.chart {
        if let Some(points) = f.history.as_deref().filter(|v| !v.is_empty()) {
            if selector {
                let mut x = w - 185.;
                for (all, caption, width) in [(false, "За год", 70.), (true, "Всё время", 101.)]
                {
                    let current = all == f.full_history;
                    let option = rect(x, 8., width, 30.)
                        .rounded(px(8.))
                        .when(current, |v| v.bg(rgb(0x424242)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(font(caption, 13., MED, if current { WHITE } else { SOFT }));
                    panel = panel.child(
                        click(
                            format!("review-span-{all}"),
                            option,
                            do_review(Action::FullHistory(q, all)),
                            cx,
                        )
                        .hover(|v| v.bg(rgb(0x494949))),
                    );
                    x += width + 3.;
                }
            }
            let window = if f.full_history {
                points
            } else {
                &points[offset..]
            };
            let bars = plot(q, window, w - 36., h - 78., cx);
            panel = reveal(panel, "review-chart-enter", bars, 46., app);
        } else {
            let message = if f.history_loading {
                "Загружаем график…"
            } else if f.history_failed {
                "Не удалось загрузить график"
            } else {
                "Нет данных для графика"
            };
            let mut line = rect(0., 44., w, h - 55.)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(16.))
                .child(font(message, 14., REG, MUTED));
            if f.history_failed {
                line = line.child(
                    btn(
                        "review-chart-retry",
                        0.,
                        0.,
                        126.,
                        32.,
                        "Повторить",
                        "refresh",
                        do_review(Action::RetryHistory(q)),
                        cx,
                    )
                    .relative(),
                );
            }
            panel = panel.child(line);
        }
    }
    (d.child(panel), y + h + 12.)
}

fn advanced(q: Query, w: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
    let columns = w >= 910.;
    let h = if columns { 166. } else { 190. };
    let mut d = panel(0., y, w, h, 14.);
    let left = ((w - 48.) * 0.56).round();
    for (n, (name, labels)) in [
        (
            "Сортировка",
            &["Полезные", "Новые", "Обновлённые", "Забавные"][..],
        ),
        ("Покупка", &["Все", "В Steam", "Вне Steam"]),
        (
            "Время в игре",
            &["Любое", "До 2 ч", "2-10 ч", "10-100 ч", "100+ ч"],
        ),
        ("Устройство", &["Любое", "В основном на Steam Deck"]),
    ]
    .into_iter()
    .enumerate()
    {
        let (x, top, width) = if columns {
            let top = 14. + 76. * (n / 2) as f32;
            let (x, width) = if n % 2 == 0 {
                (16., left)
            } else {
                (32. + left, w - 48. - left)
            };
            d = d.child(label(x, top + 8., width, name, 13., MED, MUTED));
            (x, top + 24., width)
        } else {
            let top = 12. + n as f32 * 44.;
            d = d.child(label(16., top + 17., 108., name, 13., MED, MUTED));
            (126., top, w - 142.)
        };
        let step = (width + 4.) / labels.len() as f32;
        for (i, title) in labels.iter().enumerate() {
            let value = i as u8;
            let next = match n {
                0 => Query {
                    extra_sort: if i > 1 { value } else { 0 },
                    recent: i == 1,
                    ..q
                },
                1 => Query {
                    purchase: value,
                    ..q
                },
                2 => Query { time: value, ..q },
                _ => Query { deck: i == 1, ..q },
            };
            let on = next == q;
            let tile = rect(x + step * i as f32, top, step - 4., 34.)
                .rounded(px(9.))
                .bg(rgb(if on { 0x444444 } else { 0x2c2c2c }))
                .flex()
                .items_center()
                .justify_center()
                .child(font(*title, 13., MED, if on { WHITE } else { SOFT }));
            d = d.child(
                click(
                    format!("review-option-{n}-{i}"),
                    tile,
                    do_review(Action::Filter(next)),
                    cx,
                )
                .hover(move |v| v.bg(rgb(if on { 0x505050 } else { 0x3a3a3a }))),
            );
        }
    }
    (d, h)
}

pub(super) fn controls(app: &Launcher, d: Div, w: f32, y: f32, cx: &mut Cx) -> (Div, f32) {
    let f = &app.rt.reviews;
    let q = f.query;
    let (d, y) = chart(app, d, w, y, cx);
    let (mut d, y) = super::filters(d, q, false, f.advanced, w, y, cx);
    let mid = y + 9.;
    let extra = [q.extra_sort != 0, q.purchase != 0, q.time != 0, q.deck]
        .into_iter()
        .filter(|v| *v)
        .count();
    let caption = if extra == 0 {
        "Фильтры".into()
    } else {
        format!("Фильтры · {extra}")
    };
    let more = rect(w - 140., mid - 17., 140., 34.)
        .rounded(px(10.))
        .bg(rgb(if f.advanced { 0x404040 } else { 0x292929 }))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .child(icon("filter", 16., SOFT))
        .child(font(caption, 14., MED, WHITE))
        .child(icon_for_fold(f.advanced));
    d = d.child(
        click("review-advanced", more, do_review(Action::Advanced(q)), cx)
            .hover(|v| v.bg(rgb(0x474747))),
    );
    let mut free = w - 150.;
    let initial = Query::for_app(q.app);
    if q != initial {
        free -= 110.;
        let reset = rect(free, mid - 17., 100., 34.)
            .rounded(px(9.))
            .flex()
            .items_center()
            .justify_center()
            .child(font("Сбросить", 14., MED, SOFT));
        d = d.child(
            click(
                "review-reset",
                reset,
                do_review(Action::Filter(initial)),
                cx,
            )
            .hover(|v| v.bg(rgb(HOVER))),
        );
    }
    if let Some(span) = q.dates {
        free -= 224.;
        let clear = rect(free, mid - 16., 218., 32.)
            .rounded(px(9.))
            .bg(rgb(HOVER))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(7.))
            .child(icon("calendar", 15., SOFT))
            .child(font(range(span), 13., MED, WHITE))
            .child(icon("x", 14., SOFT));
        d = d.child(
            click(
                "review-dates",
                clear,
                do_review(Action::Filter(Query { dates: None, ..q })),
                cx,
            )
            .hover(|v| v.bg(rgb(0x424242))),
        );
    }
    if let Some(total) = f.total {
        let mut stats = rect(2., mid - 16., free - 6., 32.)
            .flex()
            .items_center()
            .gap(px(7.))
            .overflow_hidden()
            .when(free > 184., |v| v.child(font("Найдено", 14., REG, MUTED)))
            .child(font(count(total.into()), 14., MED, WHITE));
        if let Some((up, down)) = f
            .balance
            .filter(|(u, d)| u.checked_add(*d) == Some(total) && free >= 414.)
        {
            for (n, symbol, tone) in [(up, "thumb-up", POSITIVE), (down, "thumb-down", NEGATIVE)] {
                stats = stats.child(icon(symbol, 15., tone).ml(px(9.))).child(font(
                    count(n.into()),
                    14.,
                    MED,
                    SOFT,
                ));
            }
        }
        d = d.child(stats);
    }
    let y = mid + 29.;
    if f.advanced {
        let (options, h) = advanced(q, w, y, cx);
        (
            reveal(d, "review-filters-enter", options, y, app),
            y + h + 12.,
        )
    } else {
        (d, y)
    }
}

#[cfg(test)]
mod tests {
    use super::{year_start, Period};
    #[test]
    fn year_retains_whole_months_and_skips_no_sparse_singleton() {
        let rows = [1675123200, 1706659200, 1709164800, 1738281600].map(|stamp| Period {
            start: stamp,
            end: stamp + 86399,
            up: 1,
            down: 0,
        });
        assert_eq!(year_start(&rows), 2);
        assert_eq!(year_start(&rows[..2]), 0);
        assert_eq!(year_start(&[]), 0);
    }
}
