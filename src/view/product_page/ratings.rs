//! Steam rating summaries and the embedded review reader on a product page.
use super::*;
use crate::{
    product_data::Review,
    review_feed::Action,
    view::reader::{ReviewList, NEGATIVE, POSITIVE},
};

const METRIC_H: f32 = 74.;

fn has_reviews(data: &Details) -> bool {
    !data.preview_comments.is_empty()
        || [&data.reviews, &data.local_reviews, &data.recent]
            .into_iter()
            .flatten()
            .any(|r| r.total > 0)
}

/// The adjusted score is an estimate based on Steam votes. The reader below
/// shows the unadjusted share for each language and period separately.
pub(super) fn overview(data: &Details, w: f32, cx: &Cx) -> (Div, f32, Option<[f32; 4]>) {
    let mut metrics = Vec::new();
    if let Some(rate) = data.steamdb_rating.filter(|v| (0.0..=100.0).contains(v)) {
        metrics.push((
            "Рейтинг",
            format!("≈ {rate:.2}%").replace('.', ","),
            "star_on",
            0xffd48c,
        ));
    }
    if let Some(n) = data.players {
        // The player count is Steam-only even if this game also has an Epic offer.
        metrics.push(("Онлайн", count(n), "steam", GREEN));
    }
    let link = has_reviews(data);
    let total = data
        .reviews
        .as_ref()
        .filter(|r| r.total > 0)
        .map(|r| count(r.total));
    // A wide overview below the gallery can fit the reader link beside the
    // metrics. The small sidebar keeps it on its own full-width row.
    let inline =
        link && total.is_some() && !metrics.is_empty() && w >= 174. * (metrics.len() + 1) as f32;
    let top = if metrics.is_empty() { 0. } else { METRIC_H };
    let height = top + if link && !inline { REVIEW_LINK } else { 0. };
    if height == 0. {
        return (div(), 0., None);
    }
    let col = w / (metrics.len() + usize::from(inline)).max(1) as f32;
    let pad = if col < 180. { 14. } else { 18. };
    let mut card = panel(0., 0., w, height, CORNER);
    for (n, (name, value, icon, tone)) in metrics.into_iter().enumerate() {
        let x = n as f32 * col;
        let space = col - pad * 2.;
        let size = if col < 180. { 20. } else { 23. };
        let width = browse::text_width(&value, size, BOLD, cx);
        let size = size * (space / (width + 3.)).min(1.);
        if n > 0 {
            card = card.child(rect(x, 14., 1., METRIC_H - 28.).bg(rgb(EDGE)));
        }
        card = card
            .child(glyph(x + pad, 21., icon, 15., tone))
            .child(label(x + pad + 21., 21., space - 21., name, 14., MED, SOFT))
            .child(label(x + pad, 49., space, value, size, BOLD, WHITE));
    }
    let target = if inline {
        let x = w - col;
        card = card
            .child(rect(x, 14., 1., METRIC_H - 28.).bg(rgb(EDGE)))
            .child(label(
                x + pad,
                21.,
                col - 2. * pad,
                "Отзывы",
                14.,
                MED,
                SOFT,
            ))
            .child(label(
                x + pad,
                49.,
                col - 2. * pad - 17.,
                total.unwrap_or_default(),
                20.,
                BOLD,
                WHITE,
            ))
            .child(glyph(w - pad - 12., METRIC_H / 2., "right", 14., SOFT));
        Some([x, 0., col, METRIC_H])
    } else if link {
        if top > 0. {
            card = card.child(rect(pad, top, w - 2. * pad, 1.).bg(rgb(EDGE)));
        }
        let row = top + REVIEW_LINK * 0.5;
        card = card
            .child(label(
                pad,
                row,
                w - 2. * pad - 20.,
                "Отзывы игроков",
                15.,
                MED,
                BRIGHT,
            ))
            .child(glyph(w - pad - 14., row, "right", 14., SOFT));
        if let Some(total) = total {
            card = card.child(
                label(pad + 125., row, w - 2. * pad - 147., total, 15., MED, SOFT)
                    .text_align(TextAlign::Right),
            );
        }
        Some([0., top, w, REVIEW_LINK])
    } else {
        None
    };
    (card, height, target)
}

// Use spare space beside a tall gallery without pushing the offers down.
pub(super) fn trend(data: &Details, w: f32, available: f32) -> Option<Div> {
    const HEIGHT: f32 = 144.;
    if available < HEIGHT || w < 260. {
        return None;
    }
    let scores = [
        ("За 30 дней", data.recent.as_ref()?),
        ("За всё время", data.reviews.as_ref()?),
    ];
    let mut card = panel(0., 0., w, HEIGHT, CORNER).child(label(
        18.,
        23.,
        w - 36.,
        "Положительные отзывы",
        15.,
        BOLD,
        WHITE,
    ));
    for (i, (period, review)) in scores.into_iter().enumerate() {
        if review.total == 0 || !(0.0..=100.0).contains(&review.rating) {
            return None;
        }
        let y = 55. + i as f32 * 46.;
        card = card
            .child(label(18., y, w - 118., period, 14., REG, SOFT))
            .child(
                label(
                    w - 99.,
                    y,
                    81.,
                    format!("{:.1} %", review.rating).replace('.', ","),
                    15.,
                    MED,
                    WHITE,
                )
                .text_align(TextAlign::Right),
            )
            .child(split_bar(18., y + 15., w - 36., review));
    }
    Some(card)
}

fn split_bar(x: f32, y: f32, width: f32, score: &Review) -> Div {
    let share = (score.rating as f32 * 0.01).clamp(0., 1.);
    let yes = (width * share).round();
    let gap = if yes >= 3. && width - yes >= 3. {
        2.
    } else {
        0.
    };
    rect(x, y, width, 6.)
        .rounded_full()
        .overflow_hidden()
        .child(
            rect(0., 0., yes, 6.)
                .rounded_l(px(3.))
                .when(yes >= width, |bar| bar.rounded_r(px(3.)))
                .bg(rgb(POSITIVE)),
        )
        .child(
            rect(yes + gap, 0., width - yes - gap, 6.)
                .rounded_r(px(3.))
                .when(yes == 0., |bar| bar.rounded_l(px(3.)))
                .bg(rgb(NEGATIVE)),
        )
}

fn summaries(mut d: Div, data: &Details, w: f32, mut y: f32, cx: &Cx) -> (Div, f32) {
    let metrics = [
        ("Все языки", &data.reviews),
        ("На русском", &data.local_reviews),
        ("За 30 дней", &data.recent),
    ]
    .into_iter()
    .filter_map(|(name, r)| Some((name, r.as_ref().filter(|v| v.total != 0)?)))
    .collect::<Vec<_>>();
    if metrics.is_empty() {
        return (d, y);
    }

    let gap = 12.;
    let width = (w + gap) / metrics.len() as f32 - gap;
    let stacked = width < 282.;
    let width = if stacked { w } else { width };
    let compact = (stacked || metrics.len() == 1) && width >= 480.;
    let text_w = if compact {
        width * 0.56 - 38.
    } else {
        width - 40.
    };
    let label_lines = metrics
        .iter()
        .map(|(_, r)| lines(&r.label, text_w, 16., MED, cx).clamp(1, 2))
        .max()
        .unwrap_or(1);
    let height = (if compact { 74. } else { 114. }) + label_lines as f32 * 22.;
    for (n, (name, r)) in metrics.iter().enumerate() {
        let x = if stacked {
            0.
        } else {
            n as f32 * (width + gap)
        };
        let tone = if r.rating >= 70. {
            POSITIVE
        } else if r.rating >= 40. {
            0xefc883
        } else {
            NEGATIVE
        };
        let caption = if r.label.is_empty() {
            "Положительных отзывов"
        } else {
            r.label.as_str()
        };
        let mut tile = panel(x, y, width, height, CORNER)
            .child(label(
                20.,
                29.,
                text_w - if compact { 0. } else { 82. },
                *name,
                15.,
                MED,
                SOFT,
            ))
            .child(
                paragraph(caption, text_w, 16., 22., label_lines, WHITE)
                    .font_weight(MED)
                    .left(px(20.))
                    .top(px(if compact { 47. } else { 54. })),
            );
        let bar_x = if compact { width * 0.56 } else { 20. };
        let bar_w = width - bar_x - 20.;
        let counts = format!("{} из {}", count(r.positive), count(r.total));
        let full = format!("Рекомендуют {counts}");
        let votes = if !compact && browse::text_width(&full, 14., REG, cx) + 4. <= bar_w {
            full
        } else {
            counts
        };
        tile = tile
            .child(
                label(
                    width - 110.,
                    30.,
                    90.,
                    format!("{:.0}%", r.rating),
                    if compact { 22. } else { 27. },
                    BOLD,
                    tone,
                )
                .text_right(),
            )
            .child(split_bar(
                bar_x,
                if compact { 53. } else { height - 46. },
                bar_w,
                r,
            ))
            .child(label(
                bar_x,
                if compact { 74. } else { height - 22. },
                bar_w,
                votes,
                14.,
                REG,
                SOFT,
            ));
        d = d.child(tile);
        if stacked {
            y += height + gap;
        }
    }
    if !stacked {
        y += height + gap;
    }
    (d, y + 6.)
}

impl Launcher {
    pub(super) fn player_reviews(
        &self,
        i: usize,
        data: &Details,
        w: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let steam = self.stores(i).0;
        if steam == 0 || !has_reviews(data) {
            return (rect(0., 0., w, 0.), 0.);
        }
        let button = if w < 400. { 42. } else { 159. };
        let mut d = rect(0., 0., w, 0.)
            .child(label(
                0.,
                18.,
                w - button - 12.,
                "Отзывы игроков",
                22.,
                BOLD,
                WHITE,
            ))
            .child(btn(
                "read-reviews",
                w - button,
                0.,
                button,
                36.,
                if button > 42. {
                    "Все отзывы"
                } else {
                    ""
                },
                "right",
                A::Ui(Cmd::Reviews(Action::Open(i))),
                cx,
            ));
        if w >= 490. {
            d = d
                .child(glyph(207., 19., "steam", 20., SOFT))
                .child(label(235., 19., 70., "Steam", 15., MED, SOFT));
        }
        let (d, y) = summaries(d, data, w, 52., cx);
        let (d, y) = self.review_list(
            d,
            steam,
            w,
            y,
            ReviewList::Product(&data.preview_comments),
            cx,
        );
        (d.h(px(y + 16.)), y + 16.)
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Details, Launcher, Review, P};
    use crate::{
        reviews::{Query, Review as Comment},
        runtime::Runtime,
    };
    use gpui::{AppContext, TestAppContext};
    use std::{sync::Arc, time::Instant};

    #[gpui::test]
    fn product_reviews_expand_individually_and_stay_scoped_to_the_game(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.rt = Runtime::preview();
            let i = a.index("cyberpunk");
            let app = a.stores(i).0;
            let q = Query::for_app(app);
            a.page = P::Game(i);
            let metric = Some(Review {
                label: "Положительные".into(),
                total: 10,
                positive: 8,
                rating: 80.,
            });
            let data = Arc::new(Details {
                reviews: metric.clone(),
                local_reviews: metric.clone(),
                recent: metric,
                preview_comments: [71, 72]
                    .into_iter()
                    .map(|id| Comment {
                        id,
                        text: "Большая игра с интересным сюжетом.\n".repeat(18),
                        recommended: id == 71,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            });
            a.rt.product_data.insert(app, data.clone());
            assert_eq!(a.player_reviews(i, &Details::default(), 840., cx).1, 0.);
            let before = a.player_reviews(i, &data, 1100., cx).1;
            assert!(a.player_reviews(i, &data, 490., cx).1 > before);
            a.review_action(Action::ProductMore(q, 71), cx);
            let first = a.player_reviews(i, &data, 1100., cx).1;
            assert!(first > before);
            a.review_action(Action::ProductMore(q, 72), cx);
            assert!(a.player_reviews(i, &data, 1100., cx).1 > first);
            a.review_action(Action::ProductMore(q, 71), cx);
            a.review_action(Action::ProductMore(Query::for_app(app + 1), 72), cx);
            a.review_action(Action::ProductMore(q, 999), cx);
            assert_eq!(a.rt.product_reviews.expanded.len(), 1);
            assert!(a.rt.product_reviews.expanded.contains(&72));
            assert!(a.rt.reviews.expanded.is_empty() && a.rt.product_reviews.loading.is_none());
            assert!(a.rt.opened.is_empty());
        });
    }
}
