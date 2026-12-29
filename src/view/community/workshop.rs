use super::*;
use crate::view::{
    article::reader_text,
    product_page::{count, loading_tile},
};
use crate::workshop::{Item, Sort};
use gpui::{Animation, AnimationExt, StyledImage};
use std::time::Duration;
mod subscriptions;

const GAP: f32 = 16.;
const STAR: u32 = 0xffd392;
const CAPTION: f32 = 106.;

fn grid(width: f32) -> (usize, f32) {
    let columns = ((width + GAP) / 252.).floor().clamp(1., 8.) as usize;
    (columns, (width + GAP) / columns as f32 - GAP)
}

fn preview(item: &Item, w: f32, h: f32, radius: f32, motion: bool) -> Div {
    let tile = rect(0., 0., w, h)
        .rounded(px(radius))
        .bg(rgb(0x151515))
        .overflow_hidden();
    let placeholder = move || {
        rect(0., 0., w, h)
            .rounded(px(radius))
            .bg(rgb(0x2d2d2d))
            .child(glyph(w * 0.5 - 16., h * 0.5, "grid", 32., MUTED))
            .into_any_element()
    };
    if let Some(image) = item
        .image
        .as_deref()
        .and_then(|url| art::workshop_cover(url, w, h, radius))
    {
        return tile.child(
            image
                .object_fit(ObjectFit::Contain)
                .id(("workshop-preview", item.id as usize))
                .with_loading(move || loading_tile(w, h, radius, motion).into_any_element())
                .with_fallback(placeholder),
        );
    }
    tile.child(placeholder())
}

fn card(item: &Item, width: f32, image_h: f32, motion: bool, cx: &Cx) -> Div {
    let (title, title_h) = card_title(&item.title, width - 32., 17., cx);
    let mut tile = rect(0., 0., width, image_h + CAPTION)
        .bg(rgb(PANEL))
        .rounded(px(18.))
        .overflow_hidden()
        .child(
            preview(item, width - 18., image_h, 12., motion)
                .left(px(9.))
                .top(px(9.)),
        )
        .child(title.left(px(16.)).top(px(image_h + 41. - title_h * 0.5)));
    let meta = if !item.author.is_empty() {
        Some(item.author.clone())
    } else if let Some(n) = item.subscriptions {
        Some(format!("Подписчики  {}", count(n)))
    } else if let Some(n) = item.views {
        Some(format!("Просмотры  {}", count(n)))
    } else {
        item.tags.first().cloned()
    };
    let y = image_h + 82.;
    let stars = item.stars.filter(|&n| n != 0);
    if let Some(s) = meta {
        let space = if stars.is_some() { 58. } else { 0. };
        tile = tile.child(label(16., y, width - 32. - space, s, 14., REG, SOFT));
    }
    if let Some(n) = stars {
        tile = tile.child(
            label(width - 73., y, 56., format!("★ {n}/5"), 14., MED, STAR)
                .text_align(TextAlign::Right),
        );
    }
    tile.hover(|s| s.bg(rgb(HOVER)))
}

fn details(item: &Item) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if let Some(n) = item.stars.filter(|&n| n != 0) {
        rows.push(("Рейтинг", format!("★ {n} из 5")));
    }
    for (name, value) in [
        ("Оценки", item.votes),
        ("Подписчики", item.subscriptions),
        ("Просмотры", item.views),
    ] {
        if let Some(n) = value {
            rows.push((name, count(n)));
        }
    }
    if let Some(size) = item.size.filter(|&n| n > 0) {
        let amount = if size < 1000 {
            format!("{size} Б")
        } else {
            crate::view::hub::bytes(size).replace('.', ",")
        };
        rows.push(("Размер", amount));
    }
    if let Some(date) = item
        .updated
        .and_then(|n| jiff::Timestamp::from_second(n.try_into().ok()?).ok())
    {
        rows.push((
            "Обновлено",
            date.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%d.%m.%Y")
                .to_string(),
        ));
    }
    rows
}

fn empty_page(following: bool, page: usize, more: bool) -> &'static str {
    match (following, page == 0 && !more) {
        (true, true) => "Для этой игры пока нет доступных подписок",
        (false, true) => "В Мастерской пока нет доступных предметов",
        (_, false) => "На этой странице нет доступных работ",
    }
}

impl Launcher {
    pub(super) fn workshop_grid(
        &self,
        mut d: Div,
        id: u32,
        (w, h): (f32, f32),
        mut y: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let hub = &self.rt.community;
        let home = hub.tab == Tab::Home;
        let subs = &hub.subscriptions;
        let following = !home && subs.active;
        let sort = hub.workshop_sort;
        let (page, batch, error) = if following {
            (subs.page, subs.batch.as_ref(), subs.error)
        } else {
            let error = match &hub.workshop {
                Load::Error(reason) => Some(*reason),
                _ => None,
            };
            (hub.workshop_page, hub.workshop.data(), error)
        };
        let more = batch.is_some_and(|b| b.more);
        let change_page = |n| {
            if following {
                Go::Subscriptions(n)
            } else {
                Go::Workshop(n, sort)
            }
        };
        if home {
            d = d.child(section_header(id, "Мастерская", Tab::Workshop, w, y, cx));
        } else {
            let owner = self.workshop_owner();
            let select = |sort| A::Community(id, Go::Workshop(0, sort));
            let mine = if owner.is_some() {
                A::Community(id, Go::Subscriptions(if following { page } else { 0 }))
            } else {
                A::Show(D::Players)
            };
            let (filters, width) = filter_group(
                "workshop-sort",
                0.,
                y,
                if following {
                    2
                } else {
                    usize::from(sort == Sort::Recent)
                },
                [
                    ("Популярные", 123., select(Sort::Popular)),
                    ("Новые", 83., select(Sort::Recent)),
                    ("Мои подписки", 142., mine),
                ],
                cx,
            );
            d = d.child(filters);
            let paged = page != 0 || more;
            let right = if paged { w - 158. } else { w };
            let min_space = if following { 156. } else { 12. };
            let start = if right - width < min_space {
                y += 48.;
                0.
            } else {
                width + 16.
            };
            if following {
                let Some(owner) = owner else {
                    return (
                        d.child(empty_results(y + 60., w, "Выберите аккаунт Steam")),
                        y + 174.,
                    );
                };
                d = d.child(subscriptions::account(
                    owner,
                    start,
                    y + 20.,
                    right - start - 52.,
                ));
                d = if subs.busy {
                    d.child(glyph(right - 29., y + 20., "clock", 18., SOFT))
                } else {
                    d.child(btn(
                        "workshop-refresh",
                        right - 40.,
                        y + 1.,
                        40.,
                        38.,
                        "",
                        "refresh",
                        A::Community(id, Go::Subscriptions(page)),
                        cx,
                    ))
                };
            }
            if paged {
                d = pager(d, id, w - 146., y + 1., page, more, change_page, cx);
            }
        }
        y += if home { 53. } else { 60. };
        if !home && !following {
            (d, y) = self.workshop_search_field(d, w, y, cx);
        }
        let retry = if following {
            Go::Subscriptions(subs.retry_page)
        } else {
            Go::Retry(Tab::Workshop)
        };
        if let Some(reason) = error {
            (d, y) = message(d, id, y, w, reason, retry, cx);
            if batch.is_none_or(|b| b.rows.is_empty()) {
                return (d, y + 32.);
            }
        }
        let (cols, cw) = grid(w);
        let image_h = ((cw - 18.) * 9. / 16.).round();
        let height = image_h + CAPTION;
        let Some(batch) = batch else {
            for col in 0..cols {
                let tile = rect(col as f32 * (cw + GAP), y, cw, height)
                    .rounded(px(18.))
                    .bg(rgb(PANEL))
                    .child(
                        loading_tile(cw - 18., image_h, 12., self.motion)
                            .left(px(9.))
                            .top(px(9.)),
                    )
                    .child(
                        rect(16., image_h + 32., cw * 0.8, 16.)
                            .rounded(px(6.))
                            .bg(rgb(EDGE)),
                    )
                    .child(
                        rect(16., image_h + 76., cw * 0.5, 13.)
                            .rounded(px(6.))
                            .bg(rgb(HOVER)),
                    );
                d = d.child(tile);
            }
            return (d, y + height + 40.);
        };
        if batch.rows.is_empty() {
            let message = if !home && !following && !hub.workshop_query.applied.is_empty() {
                "По этому запросу ничего не найдено"
            } else {
                empty_page(following, page, more)
            };
            return (d.child(empty_results(y, w, message)), y + 114.);
        }
        let limit = if home {
            cols.min(batch.rows.len())
        } else {
            batch.rows.len()
        };
        for (n, item) in batch.rows.iter().take(limit).enumerate() {
            let top = y + (n / cols) as f32 * (height + GAP);
            if top + height < self.scroll - 44. || top > self.scroll + h + 44. {
                continue;
            }
            let x = (n % cols) as f32 * (cw + GAP);
            let tile = card(item, cw, image_h, self.motion, cx)
                .top(px(top))
                .left(px(x));
            let button = click(
                format!("workshop-item-{}", item.id),
                tile,
                A::Community(id, Go::Read(Entry::Workshop(item.id))),
                cx,
            );
            d = if self.motion && !self.demo {
                d.child(button.with_animation(
                    format!("workshop-reveal-{}", item.id),
                    Animation::new(Duration::from_millis(180)).with_easing(motion::smooth),
                    move |tile, t| tile.top(px(top + 6. * (1. - t))).opacity(0.75 + 0.25 * t),
                ))
            } else {
                d.child(button)
            };
        }
        let rows_height = limit.div_ceil(cols) as f32 * (height + GAP);
        y += rows_height;
        if !home && rows_height > h && (page != 0 || batch.more) {
            if let Some(reason) = error {
                (d, y) = message(d, id, y, w, reason, retry, cx);
            }
            d = d.child(
                rect(0., y + 8., w, 38.)
                    .id("workshop-page-footer")
                    .child(pager(
                        rect(0., 0., w, 38.),
                        id,
                        (w - 146.) * 0.5,
                        0.,
                        page,
                        batch.more,
                        change_page,
                        cx,
                    )),
            );
            y += 56.;
        }
        (d, y + 32.)
    }

    pub(super) fn workshop_details(
        &self,
        app: u32,
        game: usize,
        key: u64,
        width: f32,
        h: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let w = width.min(920.);
        let top = if self.rt.prefs.top_nav { 26. } else { 42. };
        let mut d = rect((width - w) * 0.5, 0., w, h)
            .child(btn(
                "workshop-back",
                0.,
                top,
                42.,
                42.,
                "",
                "back",
                A::Back,
                cx,
            ))
            .child(label(
                60.,
                top + 9.,
                w - 64.,
                self.games[game].title.clone(),
                17.,
                MED,
                WHITE,
            ))
            .child(label(60., top + 33., w - 64., "Мастерская", 14., REG, SOFT));
        let hub = &self.rt.community;
        let Some(item) = hub.workshop_item(key) else {
            return (d, h);
        };
        let mut y = top + 79.;
        let size = if w < 700. { 26. } else { 33. };
        let n = lines(&item.title, w, size, BOLD, cx).max(1);
        d = d.child(
            paragraph(&item.title, w, size, size + 10., n, WHITE)
                .font_weight(BOLD)
                .top(px(y)),
        );
        y += n as f32 * (size + 10.) + 7.;
        if !item.author.is_empty() {
            d = d
                .child(glyph(0., y + 10., "person", 17., SOFT))
                .child(label(
                    26.,
                    y + 10.,
                    w - 26.,
                    item.author.clone(),
                    16.,
                    MED,
                    SOFT,
                ));
            y += 30.;
        }
        (d, y) = self.subscription_panel(d, app, key, w, y + 12., cx);
        let facts = details(item);
        let paired = w >= 628. && !facts.is_empty() && item.image.is_some();
        let image_w = if paired {
            (w * 0.46).round()
        } else {
            w.min(540.)
        };
        let facts_h = 22. + 33. * facts.len() as f32;
        let mut height = if facts.is_empty() { 0. } else { facts_h };
        y += 14.;
        if item.image.is_some() {
            let frame_h = (image_w * 9. / 16.).round();
            let image_h = if paired {
                frame_h.max(facts_h)
            } else {
                frame_h
            };
            if self.scroll < y + image_h {
                let left = if paired { 0. } else { (w - image_w) * 0.5 };
                d = d.child(
                    preview(item, image_w, image_h, 15., self.motion)
                        .top(px(y))
                        .left(px(left)),
                );
            }
            if paired {
                height = image_h;
            } else {
                y += image_h;
                if !facts.is_empty() {
                    y += 16.;
                }
            }
        }
        if !facts.is_empty() {
            let x = if paired { image_w + 22. } else { 0. };
            let right = w - x;
            let mut stats = panel(x, y, right, height, 15.);
            let step = (height - 22.) / facts.len() as f32;
            for (n, (name, value)) in facts.into_iter().enumerate() {
                let mid = 11. + step * (n as f32 + 0.5);
                let color = if name == "Рейтинг" {
                    STAR
                } else {
                    BRIGHT
                };
                stats = stats
                    .child(label(18., mid, 124., name, 15., REG, SOFT))
                    .child(
                        label(146., mid, right - 166., value, 16., MED, color)
                            .text_align(TextAlign::Right),
                    );
            }
            d = d.child(stats);
            y += height;
        }
        if !item.tags.is_empty() {
            let tags = item.tags.join("   ·   ");
            let n = lines(&tags, w, 15., MED, cx).max(1);
            d = d.child(
                paragraph(&tags, w, 15., 22., n, SOFT)
                    .font_weight(MED)
                    .top(px(y + 16.)),
            );
            y += n as f32 * 22. + 16.;
        }
        y += 26.;
        d = d.child(rect(0., y, w, 1.).bg(rgb(EDGE))).child(label(
            0.,
            y + 38.,
            w,
            "Описание",
            23.,
            BOLD,
            WHITE,
        ));
        y += 68.;
        if !matches!(hub.doc.body, Load::Ready(_)) && !item.summary.is_empty() {
            let n = lines(&item.summary, w, 17., REG, cx).min(5);
            d = d.child(paragraph(&item.summary, w, 17., 26., n, BRIGHT).top(px(y)));
            y += n as f32 * 26. + 18.;
        }
        match &hub.doc.body {
            Load::Ready(data) => {
                (d, y) = reader_text(
                    d,
                    (0., y, w),
                    (self.scroll, h),
                    w < 700.,
                    &data.text,
                    &mut hub.doc.lines.borrow_mut(),
                    cx,
                )
            }
            Load::Error(reason) => {
                (d, y) = message(
                    d,
                    app,
                    y,
                    w,
                    reason,
                    Go::RetryEntry(Entry::Workshop(key)),
                    cx,
                )
            }
            Load::Idle | Load::Waiting(_) => {
                d = d.child(label(0., y + 12., w, "Загружаем описание…", 16., MED, SOFT));
                y += 44.;
            }
        }
        (d, y + 50.)
    }
}
