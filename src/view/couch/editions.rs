//! Full-height product sections. The rail and the confirmation sheet use
//! exactly the same bound offers, including their regional prices.
use super::*;
use crate::couch::basket::{Caption, Row};
use crate::product_data::Details;
use crate::view::browse::Quote;
use crate::view::product_page::{count, lines, paragraph};

struct Section {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    s: f32,
}

impl Section {
    fn new(l: Layout) -> Self {
        let s = l.scale.min(l.h / 730.).min(l.w / 1190.);
        let w = (l.w - 2. * l.pad).min(1510. * s);
        let h = 448. * s;
        Self {
            x: (l.w - w) * 0.5,
            y: (l.h - h) * 0.54,
            w,
            h,
            s,
        }
    }

    fn start(
        &self,
        l: Layout,
        card: &ProductCard,
        game: &str,
        title: &'static str,
        index: usize,
        total: usize,
        cx: &mut Cx,
    ) -> Div {
        let Self { x, y, w, s, .. } = *self;
        let mut view = rect(0., 0., l.w, l.h)
            .overflow_hidden()
            .child(label(
                x,
                y - 110. * s,
                w,
                game.to_owned(),
                19. * s,
                MED,
                SILVER,
            ))
            .child(label(
                x,
                y - 61. * s,
                w - 225. * s,
                title,
                42. * s,
                MED,
                WHITE,
            ));
        if total > 1 {
            let left = x + w - 204. * s;
            view = view.child(
                label(
                    left + 48. * s,
                    y - 56. * s,
                    108. * s,
                    format!("{} / {}", index + 1, total),
                    19. * s,
                    MED,
                    WHITE,
                )
                .text_center(),
            );
            for (dx, key, symbol) in [(0., Pad::Left, "left"), (156., Pad::Right, "right")] {
                view = view.child(control(
                    format!("tv-{title}-{symbol}"),
                    rect(left + dx * s, y - 80. * s, 48. * s, 48. * s)
                        .rounded_full()
                        .bg(rgba(0xffffff21))
                        .child(glyph(14. * s, 24. * s, symbol, 20. * s, WHITE)),
                    Press::Product(card.page_token, key, None),
                    cx,
                ));
            }
        }
        view
    }

    fn finish(
        &self,
        view: Div,
        card: &ProductCard,
        hints: Hints,
        id: &str,
        pages: usize,
        buttons: &[(Pad, &'static str)],
        cx: &mut Cx,
    ) -> Div {
        let s = self.s;
        let mut bar = rect(self.x, self.y + self.h + 47. * s, self.w, 54. * s)
            .flex()
            .items_center()
            .gap(px(34. * s));
        for &(key, text) in buttons {
            bar = bar.child(control(
                format!("tv-{id}-{key:?}"),
                hint_node(key, text, hints, s, key == Pad::A),
                Press::Product(card.page_token, key, None),
                cx,
            ));
        }
        let painted = card.on_page_paint(id == "editions", pages);
        view.child(bar).child(
            canvas(|_, _, _| (), move |_, _, _, _| painted())
                .absolute()
                .top_0()
                .left_0()
                .size(px(1.)),
        )
    }
}

fn edition_tile(
    card: &ProductCard,
    n: usize,
    symbol: &str,
    title: &str,
    row: &Row,
    width: f32,
    height: f32,
    s: f32,
    price: Div,
) -> Div {
    let active = card.edition == n;
    let radius = 19. * s;
    let pad = 24. * s;
    let inner = width - pad * 2.;
    let cover = height - 220. * s;
    let mut shots = card.shots.iter().filter(|shot| shot.trailer.is_none());
    let count = shots.clone().count();
    let shot = shots.nth(n % count.max(1));
    let image = shot.map_or((card.background, art::Kind::Hero), |shot| shot.full);
    let preview = shot.map_or((card.background, art::Kind::Small), |shot| shot.thumb);
    let mut tile = rect(0., 0., width, height)
        .rounded(px(radius))
        .overflow_hidden()
        .bg(rgb(if active { 0x263346 } else { 0x191e28 }));
    if image.0 != "custom" {
        let mut photo = picture(image.0, image.1, width, cover, 0.)
            .rounded_t(px(radius))
            .object_fit(ObjectFit::Cover);
        if preview != image {
            photo = photo.with_fallback(move || {
                picture(preview.0, preview.1, width, cover, 0.)
                    .rounded_t(px(radius))
                    .object_fit(ObjectFit::Cover)
                    .into_any_element()
            });
        }
        tile = tile.child(rect(0., 0., width, cover).overflow_hidden().child(photo));
    }
    tile
        .child(
            rect(0., cover - 72. * s, width, 72. * s).bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0x00000000), 0.),
                linear_color_stop(rgba(0x000000a6), 1.),
            )),
        )
        .child(
            rect(17. * s, 17. * s, 44. * s, 44. * s)
                .rounded_full()
                .bg(rgba(0x090d14e0))
                .child(glyph(10. * s, 22. * s, symbol, 24. * s, WHITE)),
        )
        .child(label(
            pad,
            cover + 31. * s,
            inner,
            row.detail.clone(),
            16. * s,
            MED,
            ICE,
        ))
        .child(
            rect(pad, cover + 53. * s, inner, 85. * s)
                .text_size(px(23. * s))
                .line_height(px(28. * s))
                .font_weight(MED)
                .text_color(rgb(WHITE))
                .line_clamp(3)
                .child(display_text(title.to_owned())),
        )
        .child(rect(pad, height - 71. * s, inner, 1.).bg(rgba(0xffffff26)))
        .child(rect(pad, height - 61. * s, inner, 50. * s).child(price))
}

impl Launcher {
    pub(super) fn couch_editions_view(&self, l: Layout, card: &ProductCard, cx: &mut Cx) -> Div {
        let f = Section::new(l.product_column(card.home));
        let s = f.s;
        let rows = card.catalogue.as_ref().and_then(|sheet| {
            sheet
                .basket
                .as_ref()
                .map(|catalogue| (sheet, &catalogue.rows))
        });
        let total = rows.map_or(0, |(_, rows)| rows.len());
        let mut view = f.start(
            l,
            card,
            &self.games[card.index].title,
            "Издания и комплекты",
            card.edition,
            total,
            cx,
        );
        let mut buttons = vec![];
        if let Some((sheet, rows)) = rows.filter(|_| total > 0) {
            let gap = 26. * s;
            let columns = total.clamp(2, 3);
            let width = ((f.w + gap) / columns as f32 - gap).min(540. * s);
            let step = width + gap;
            let start = (card.edition_scroll - 1.).clamp(0., total.saturating_sub(columns) as f32);
            let center = (f.w + gap - step * total.min(columns) as f32) * 0.5;
            let mut rail =
                rect(f.x - 12. * s, f.y - 20. * s, f.w + 24. * s, f.h + 40. * s).overflow_hidden();
            for (n, &(choice, ref row)) in rows
                .iter()
                .enumerate()
                .skip(start.floor() as usize)
                .take(columns + 1)
            {
                let Some((symbol, title, order)) = sheet.choices.get(choice) else {
                    continue;
                };
                let x = 12. * s + center + (n as f32 - start) * step;
                let active = n == card.edition;
                // Only a base store action may use the game's own quote.
                // Packages and bundles have separate store-provided prices.
                let quote = if matches!(order, Order::Act(_)) && row.discount == 0 {
                    let store = if *symbol == "steam" { Store::Steam } else { Store::Epic };
                    self.tv_product_quote(card.index, store, &row.price)
                } else {
                    Quote {
                        current: &row.price,
                        previous: match &row.caption {
                            Some(Caption::Previous(price)) => Some(price.as_str()),
                            _ => None,
                        },
                        sale: u32::from(row.discount),
                    }
                };
                let price = storefront::quote_line(quote, None, width - 48. * s, 1.24 * s, false, cx);
                let tile = rect(x, 20. * s, width, f.h)
                    .when(active, |tile| tile.child(glow(width, f.h, 19. * s, s)))
                    .child(edition_tile(card, n, symbol, title, row, width, f.h, s, price));
                rail = rail.child(control(
                    format!("tv-edition-{n}"),
                    tile,
                    Press::Product(card.page_token, Pad::A, Some(n)),
                    cx,
                ));
            }
            view = view.child(rail);
            buttons.push((Pad::A, "Выбрать издание"));
        } else {
            let message = if self.product_loading(card.index) {
                "Проверяем цены и доступные издания…"
            } else {
                "Сейчас для этого региона нет доступных предложений."
            };
            view = view.child(label(
                f.x,
                f.y + f.h * 0.5,
                f.w,
                message,
                25. * s,
                MED,
                SILVER,
            ));
        }
        buttons.extend([(Pad::Down, "Отзывы"), (Pad::B, "К обзору")]);
        f.finish(view, card, self.couch_hints(), "editions", 1, &buttons, cx)
    }

    pub(super) fn couch_reviews_view(&self, l: Layout, card: &ProductCard, cx: &mut Cx) -> Div {
        let f = Section::new(l.product_column(card.home));
        let s = f.s;
        let data = self.product_details(card.index);
        let reviews = data.map_or(&[][..], |d| d.preview_comments.as_slice());
        let mut view = f.start(
            l,
            card,
            &self.games[card.index].title,
            "Отзывы игроков",
            card.review,
            reviews.len(),
            cx,
        );
        let mut buttons = vec![];
        let mut pages = 1;
        let has_scores = data.is_some_and(|d| {
            d.reviews.is_some() || d.recent.is_some() || d.local_reviews.is_some()
        });
        let left = if has_scores { f.w * 0.32 } else { 0. };
        if let Some(details) = data.filter(|_| has_scores) {
            view = view.child(scores(details, &f, left - 26. * s));
        }
        let width = f.w - left;
        let mut panel = rect(f.x + left, f.y, width, f.h)
            .rounded(px(20. * s))
            .bg(rgba(0x171d28ed))
            .overflow_hidden();
        let inner = width - 72. * s;
        let pad = 36. * s;
        if let Some(review) = reviews.get(card.review) {
            let (symbol, verdict, tone) = if review.recommended {
                ("thumb-up", "Рекомендует", 0x9ed8ff)
            } else {
                ("thumb-down", "Не рекомендует", 0xffafa3)
            };
            let meta = match (review.minutes, review.date.is_empty()) {
                (0, _) => review.date.clone(),
                (n, true) => format!("{} мин в игре", count(n)),
                (n, false) => format!("{}   ·   {} мин в игре", review.date, count(n)),
            };
            let size = 21. * s;
            let line = 30. * s;
            let rows = 9;
            let text = display_text(review.text.clone());
            let length = lines(&text, inner, size, REG, cx).max(1);
            pages = length.div_ceil(rows);
            let page = card.review_page.min(pages - 1);
            panel = panel
                .child(glyph(pad, 51. * s, symbol, 31. * s, tone))
                .child(label(
                    pad + 48. * s,
                    51. * s,
                    inner * 0.44,
                    verdict,
                    23. * s,
                    MED,
                    tone,
                ))
                .child(
                    label(
                        pad + inner * 0.5,
                        51. * s,
                        inner * 0.5,
                        meta,
                        16. * s,
                        MED,
                        SILVER,
                    )
                    .text_right(),
                )
                .child(
                    rect(pad, 93. * s, inner, rows as f32 * line)
                        .overflow_hidden()
                        .child(
                            paragraph(&text, inner, size, line, length, WHITE)
                                .top(px(-((page * rows) as f32) * line)),
                        ),
                )
                .child(rect(pad, f.h - 68. * s, inner, 1.).bg(rgba(0xffffff26)))
                .child(glyph(pad, f.h - 34. * s, "steam", 22. * s, SILVER))
                .child(label(
                    pad + 34. * s,
                    f.h - 34. * s,
                    inner * 0.7,
                    format!("Сочли полезным   ·   {}", count(review.helpful)),
                    16. * s,
                    MED,
                    SILVER,
                ));
            if pages > 1 {
                panel = panel.child(
                    label(
                        pad,
                        f.h - 34. * s,
                        inner,
                        format!("Стр. {} из {pages}", page + 1),
                        16. * s,
                        MED,
                        SILVER,
                    )
                    .text_right(),
                );
                if page > 0 {
                    buttons.push((Pad::Up, "Выше"));
                }
                if page + 1 < pages {
                    buttons.push((Pad::Down, "Читать дальше"));
                }
            }
        } else {
            let message = if self.product_loading(card.index)
                || self
                    .rt
                    .product_loading
                    .contains(&format!("s-{}", self.stores(card.index).0))
            {
                "Загружаем отзывы…"
            } else if self.stores(card.index).0 == 0 {
                "Магазин не предоставил тексты отзывов."
            } else {
                "Для предпросмотра нет отзывов на русском языке."
            };
            panel = panel
                .child(label(pad, f.h * 0.5, inner, message, 21. * s, MED, SILVER).text_center());
        }
        buttons.push((Pad::B, "К изданиям"));
        f.finish(
            view.child(panel),
            card,
            self.couch_hints(),
            "reviews",
            pages,
            &buttons,
            cx,
        )
    }
}

fn scores(data: &Details, f: &Section, w: f32) -> Div {
    let s = f.s;
    let pad = 28. * s;
    let width = w - pad * 2.;
    let mut panel = rect(f.x, f.y, w, f.h)
        .rounded(px(20. * s))
        .bg(rgba(0x171d28ed));
    let mut y = 37. * s;
    for (name, score) in [
        ("Все отзывы Steam", &data.reviews),
        ("Последние 30 дней", &data.recent),
        ("На русском языке", &data.local_reviews),
    ] {
        let Some(score) = score.as_ref().filter(|r| r.total > 0) else {
            continue;
        };
        let tone = if score.rating >= 70. {
            0x9ed8ff
        } else if score.rating >= 40. {
            0xffd48c
        } else {
            0xffafa3
        };
        panel = panel
            .child(label(pad, y, width, name, 18. * s, MED, SILVER))
            .child(label(
                pad,
                y + 44. * s,
                width,
                format!("{:.0}%", score.rating),
                32. * s,
                BOLD,
                tone,
            ))
            .child(
                label(
                    pad,
                    y + 46. * s,
                    width,
                    format!("из {}", count(score.total)),
                    17. * s,
                    MED,
                    SILVER,
                )
                .text_right(),
            )
            .child(
                rect(pad, y + 79. * s, width, 7. * s)
                    .rounded_full()
                    .bg(rgba(0xffffff24))
                    .child(
                        rect(
                            0.,
                            0.,
                            width * (score.rating as f32 / 100.).clamp(0., 1.),
                            7. * s,
                        )
                        .rounded_full()
                        .bg(rgb(tone)),
                    ),
            );
        y += 141. * s;
    }
    panel
}
