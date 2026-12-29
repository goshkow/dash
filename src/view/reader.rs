mod history;
use super::product_page::{count, lines, paragraph};
use super::profile::{profile_back, BACK_SPACE};
use super::*;
use crate::{
    review_feed::Action,
    reviews::{Query, Review},
};

pub(super) const POSITIVE: u32 = 0x94d8a8;
pub(super) const NEGATIVE: u32 = 0xf39b93;

pub(super) enum ReviewList<'a> {
    Product(&'a [Review]),
    Reader(f32),
}

fn do_review(command: Action) -> A {
    A::Ui(Cmd::Reviews(command))
}

fn filters(
    mut d: Div,
    q: Query,
    inline: bool,
    advanced: bool,
    w: f32,
    mut y: f32,
    cx: &mut Cx,
) -> (Div, f32) {
    let select = |next| {
        do_review(if inline {
            Action::ProductFilter(next)
        } else {
            Action::Filter(next)
        })
    };
    let group = w.min(418.);
    let small = group < 405.;
    let mut x = 4.;
    d = d.child(rect(0., y, group, 40.).bg(rgb(PANEL)).rounded(px(11.)));
    for (filter, title, symbol, tone, width) in [
        (0, "Все", "", WHITE, 60.),
        (
            1,
            if small {
                "За"
            } else {
                "Положительные"
            },
            "thumb-up",
            POSITIVE,
            (group - 68.) * 0.5,
        ),
        (
            2,
            if small {
                "Против"
            } else {
                "Отрицательные"
            },
            "thumb-down",
            NEGATIVE,
            (group - 68.) * 0.5,
        ),
    ] {
        let active = q.filter == filter;
        let option = rect(x, y + 4., width, 32.)
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(7.))
            .when(active, |s| s.bg(rgb(0x424242)))
            .when(!symbol.is_empty(), |s| s.child(icon(symbol, 15., tone)))
            .child(font(title, 14., MED, if active { WHITE } else { SOFT }));
        d = d.child(
            click(
                format!("rating-{filter}"),
                option,
                select(Query { filter, ..q }),
                cx,
            )
            .hover(move |el| el.bg(rgb(if active { 0x484848 } else { 0x343434 }))),
        );
        x += width;
    }

    let wrap = w < group + 378.;
    if wrap {
        y += 48.;
    }
    if advanced {
        let x = if wrap { 0. } else { w - 158. };
        d = d.child(btn(
            "review-lang",
            x,
            y,
            w - x,
            40.,
            if q.language_all {
                "Все языки"
            } else {
                "На русском"
            },
            "filter",
            select(Query {
                language_all: !q.language_all,
                ..q
            }),
            cx,
        ));
        return (d, y + 55.);
    }
    let controls = w.min(360.);
    let mut x = if wrap { 0. } else { w - controls };
    for (next, title, name, icon, width) in [
        (
            Query {
                recent: q.sort_id() == 0,
                extra_sort: 0,
                ..q
            },
            match (q.sort_id(), w < 348.) {
                (2, _) => "Обновлённые",
                (3, _) => "Забавные",
                (1, false) => "Сначала новые",
                (0, false) => "Сначала полезные",
                (1, true) => "Новые",
                _ => "Полезные",
            },
            "sort-reviews",
            "sort",
            controls * 0.54,
        ),
        (
            Query {
                language_all: !q.language_all,
                ..q
            },
            if q.language_all {
                "Все языки"
            } else {
                "На русском"
            },
            "review-lang",
            "filter",
            controls * 0.46 - 8.,
        ),
    ] {
        d = d.child(btn(name, x, y, width, 40., title, icon, select(next), cx));
        x += width + 8.;
    }
    (d, y + 55.)
}

impl Launcher {
    pub(super) fn review_list(
        &self,
        d: Div,
        app: u32,
        w: f32,
        top: f32,
        list: ReviewList<'_>,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let inline = matches!(list, ReviewList::Product(_));
        let (feed, q, rows, visible_area) = match list {
            ReviewList::Product(initial) => {
                let feed = &self.rt.product_reviews;
                let query = feed.product_query(app);
                (feed, query, feed.product_rows(query, initial), None)
            }
            ReviewList::Reader(h) => {
                let feed = &self.rt.reviews;
                (
                    feed,
                    feed.query,
                    feed.rows(),
                    Some((self.scroll - 16., self.scroll + h + 32.)),
                )
            }
        };
        let current = q == feed.query;
        let (mut d, mut y) = if inline {
            filters(d, q, true, false, w, top, cx)
        } else {
            history::controls(self, d, w, top, cx)
        };
        let wide = w >= 770.;
        let small = w < 446.;
        let x = if wide { 256. } else { 20. };
        let note_w = w - x - 20.;
        for review in rows {
            let id = review.id;
            let expanded = current && feed.expanded.contains(&id);
            let body = if inline && !expanded {
                review.excerpt()
            } else {
                std::borrow::Cow::Borrowed(review.text.as_str())
            };
            let fit = if inline && !expanded {
                lines(&body, note_w, 16., REG, cx).max(1)
            } else {
                let mut metrics = feed.layout.borrow_mut();
                let cached = metrics.entry(id).or_default();
                if cached.0 != note_w.to_bits() {
                    *cached = (note_w.to_bits(), lines(&body, note_w, 16., REG, cx).max(1));
                }
                cached.1
            };
            let limit = if inline { 4 } else { 5 };
            let reply = if !inline && !review.reply.is_empty() {
                let mut metrics = feed.reply_layout.borrow_mut();
                let cached = metrics.entry(id).or_default();
                if cached.0 != note_w.to_bits() {
                    *cached = (
                        note_w.to_bits(),
                        lines(&review.reply, note_w - 30., 15., REG, cx).max(1),
                    );
                }
                cached.1
            } else {
                0
            };
            let fold = expanded || fit > limit || body.as_ref() != review.text || reply > 3;
            let visible = if expanded { fit } else { fit.min(limit) };
            let text_top = if wide {
                48.
            } else if small {
                100.
            } else {
                72.
            };
            let mut text_bottom = text_top + visible as f32 * 23.;
            let info_y = text_bottom;
            let info = !inline && (review.early || review.gifted || review.funny > 0);
            if info {
                text_bottom += 28.;
            }
            let response_y = text_bottom + 12.;
            let response_lines = if expanded { reply } else { reply.min(3) };
            let response_h = 50. + response_lines as f32 * 21.;
            if reply > 0 {
                text_bottom = response_y + response_h;
            }
            let footer = fold || (!wide && review.author.is_some());
            let mut height = text_bottom + if footer { 57. } else { 20. };
            if wide && review.author.is_some() {
                height = height.max(128.);
            }
            if visible_area.is_none_or(|(start, end)| y + height >= start && y < end) {
                let (vote, symbol, tone, tint) = if review.recommended {
                    ("Рекомендует", "thumb-up", POSITIVE, 0x94d8a81b)
                } else {
                    ("Не рекомендует", "thumb-down", NEGATIVE, 0xf39b931b)
                };
                let play = if review.minutes >= 60 {
                    format!("{} ч в игре", count(review.minutes / 60))
                } else {
                    format!("{} мин в игре", review.minutes)
                };
                let mut card = panel(0., y, w, height, 14.)
                    .overflow_hidden()
                    .child(
                        rect(20., 18., 40., 40.)
                            .bg(rgba(tint))
                            .rounded(px(11.))
                            .child(glyph(9., 20., symbol, 22., tone)),
                    )
                    .child(label(72., 27., 158., vote, 16., BOLD, tone))
                    .child(label(72., 49., 158., play, 14., REG, SOFT));
                if wide {
                    card = card.child(rect(x - 21., 20., 1., height - 40.).bg(rgb(EDGE)));
                }
                if let Some(person) = review.author {
                    card = card.child(btn(
                        format!("reviewer-{id}"),
                        if wide { 20. } else { w - 118. },
                        height - 49.,
                        98.,
                        32.,
                        "Автор",
                        "person",
                        do_review(Action::Profile(person)),
                        cx,
                    ));
                }
                let at = match library::now().checked_sub(review.timestamp) {
                    Some(v) if v < 60 => "Только что".into(),
                    Some(v) if v < 3600 => format!("{} мин назад", v / 60),
                    Some(v) if v < 86400 => format!("{} ч назад", v / 3600),
                    _ => review.date.clone(),
                };
                let date = if q.language_all && !review.language.is_empty() {
                    let language = match review.language.as_str() {
                        "english" => "Английский",
                        "russian" => "Русский",
                        "ukrainian" => "Украинский",
                        "schinese" | "tchinese" => "Китайский",
                        "japanese" => "Японский",
                        "koreana" => "Корейский",
                        "german" => "Немецкий",
                        "italian" => "Итальянский",
                        "spanish" | "latam" => "Испанский",
                        "polish" => "Польский",
                        "turkish" => "Турецкий",
                        "french" => "Французский",
                        "portuguese" | "brazilian" => "Португальский",
                        other => other,
                    };
                    format!("{at}   ·   {language}")
                } else {
                    at
                };
                let right = !wide && !small;
                let date_x = if right { 237. } else { x };
                let date_w = if right {
                    w - date_x - 20.
                } else {
                    note_w - 138.
                };
                let line = if small { 78. } else { 27. };
                card = card
                    .child(
                        label(date_x, line, date_w, date, 14., MED, SOFT)
                            .when(right, |d| d.text_right()),
                    )
                    .child(
                        label(
                            w - 157.,
                            if right { 49. } else { line },
                            137.,
                            format!("Полезно   ·   {}", count(review.helpful)),
                            14.,
                            MED,
                            SOFT,
                        )
                        .text_right(),
                    )
                    .child(
                        paragraph(&body, note_w, 16., 23., visible, WHITE)
                            .left(px(x))
                            .top(px(text_top)),
                    );
                if info {
                    let mut tags = vec![];
                    if review.early {
                        tags.push("Ранний доступ".to_owned());
                    }
                    if review.gifted {
                        tags.push("Получено бесплатно".to_owned());
                    }
                    if review.funny > 0 {
                        tags.push(format!("Забавно  ·  {}", count(review.funny)));
                    }
                    card = card.child(label(
                        x,
                        info_y + 18.,
                        note_w,
                        tags.join("    ·    "),
                        13.,
                        MED,
                        MUTED,
                    ));
                }
                if reply > 0 {
                    card = card.child(
                        rect(x, response_y, note_w, response_h)
                            .bg(rgba(0x84baf716))
                            .rounded(px(11.))
                            .overflow_hidden()
                            .child(label(
                                15.,
                                20.,
                                note_w - 30.,
                                "Ответ разработчика",
                                14.,
                                BOLD,
                                0xaccff5,
                            ))
                            .child(
                                paragraph(
                                    &review.reply,
                                    note_w - 30.,
                                    15.,
                                    21.,
                                    response_lines,
                                    SOFT,
                                )
                                .left(px(15.))
                                .top(px(37.)),
                            ),
                    );
                }
                if fold {
                    card = card.child(
                        click(
                            format!("more-{id}"),
                            rect(
                                x - 6.,
                                text_bottom + 8.,
                                if w < 348. { 112. } else { 177. },
                                32.,
                            )
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .pl(px(6.))
                            .gap(px(5.))
                            .child(font(
                                if expanded {
                                    "Свернуть"
                                } else if w < 348. {
                                    "Читать"
                                } else {
                                    "Читать полностью"
                                },
                                14.,
                                MED,
                                SOFT,
                            ))
                            .child(icon_for_fold(expanded)),
                            do_review(if inline {
                                Action::ProductMore(q, id)
                            } else {
                                Action::More(id)
                            }),
                            cx,
                        )
                        .hover(|s| s.bg(rgb(HOVER))),
                    );
                }
                d = d.child(card);
            }
            y += height + 14.;
        }
        if rows.is_empty() {
            let failed = current && feed.failed.is_some();
            let status = if failed {
                "Не удалось загрузить отзывы из Steam"
            } else if current && feed.loading.is_some() {
                "Загружаем отзывы…"
            } else if inline && q == Query::for_app(app) {
                "Выберите другой фильтр или откройте все отзывы"
            } else {
                "По этим фильтрам отзывов нет"
            };
            let retry = failed && inline;
            let status_h = if retry { 116. } else { 86. };
            d = d.child(
                panel(0., y, w, status_h, 14.).child(
                    label(
                        14.,
                        if retry { 30. } else { 43. },
                        w - 28.,
                        status,
                        15.,
                        MED,
                        SOFT,
                    )
                    .text_center(),
                ),
            );
            if retry {
                d = d.child(btn(
                    "retry-inline-reviews",
                    (w - 138.) * 0.5,
                    y + 56.,
                    138.,
                    36.,
                    "Повторить",
                    "",
                    do_review(Action::ProductFilter(q)),
                    cx,
                ));
            }
            y += status_h + 12.;
        }
        (d, y)
    }

    pub(super) fn review_page(&self, id: u32, width: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let f = &self.rt.reviews;
        let w = width.min(1120.);
        let game = self.games.iter().find(|g| g.steam == id && !self.hidden(g));
        let title = self
            .rt
            .product_data
            .get(&id)
            .map(|p| p.title.as_str())
            .filter(|v| !v.is_empty())
            .or_else(|| game.map(|g| g.title.as_str()))
            .unwrap_or("Steam");
        let show_store = w >= 480.;
        let text_width = w - BACK_SPACE - if show_store { 100. } else { 0. };
        let d = rect((width - w) * 0.5, 0., w, h)
            .child(profile_back("read-back", 0., 43., cx))
            .child(label(
                BACK_SPACE,
                49.,
                text_width,
                "Отзывы игроков",
                if text_width < 240. { 23. } else { 28. },
                BOLD,
                WHITE,
            ))
            .child(label(
                BACK_SPACE,
                82.,
                text_width,
                title.to_owned(),
                15.,
                MED,
                SOFT,
            ))
            .when(show_store, |d| {
                d.child(glyph(w - 84., 59., "steam", 19., SOFT))
                    .child(label(w - 56., 59., 56., "Steam", 15., MED, SOFT))
            });
        if id != f.query.app || self.blocked(id, title) {
            return (d, 125.);
        }
        let (mut d, mut y) = self.review_list(d, id, w, 123., ReviewList::Reader(h), cx);
        if let Some(index) = f.failed {
            d = d.child(btn(
                "retry-reviews",
                w - 182.,
                y,
                182.,
                38.,
                "Повторить",
                "",
                do_review(Action::Page(index)),
                cx,
            ));
            y += 55.;
        } else if f.page > 0 || f.has_next() {
            let mid = w * 0.5;
            if f.page > 0 {
                d = d.child(btn(
                    "prev-reviews",
                    mid - 190.,
                    y,
                    122.,
                    40.,
                    "Назад",
                    "left",
                    do_review(Action::Page(f.page - 1)),
                    cx,
                ));
            }
            d = d.child(
                label(
                    mid - 60.,
                    y + 20.,
                    120.,
                    if f.loading.is_some() {
                        "Загрузка".into()
                    } else {
                        format!("Страница {}", f.page + 1)
                    },
                    14.,
                    MED,
                    SOFT,
                )
                .text_center(),
            );
            if f.has_next() {
                d = d.child(btn(
                    "next-reviews",
                    mid + 68.,
                    y,
                    122.,
                    40.,
                    "Дальше",
                    "right",
                    do_review(Action::Page(f.page + 1)),
                    cx,
                ));
            }
            y += 50.;
        }
        (d.h(px(y + 30.)), y + 30.)
    }
}

fn icon_for_fold(expanded: bool) -> Svg {
    icon(if expanded { "up" } else { "down" }, 16., SOFT)
}
