//! Public Steam badges and games, drawn inside the current profile.
use super::*;
use crate::profile::{
    badges, games,
    shelves::{Action, Data, Kind, Sort, State},
};
use crate::view::product_page::loading_tile;

pub(super) const PAD: f32 = 20.;
const HEAD: f32 = 88.;
const GAP: f32 = 8.;
const BLUE: u32 = 0x8dd3ff;

// A public badge page can hold 150 images. Only request the viewport,
// plus a short runway before a row becomes visible.
fn visible_rows(count: usize, row: f32, top: f32, scroll: f32, h: f32) -> std::ops::Range<usize> {
    let pitch = row + GAP;
    let first = ((scroll - top - 16.) / pitch).floor() as usize;
    let end = ((scroll + h - top + 16.) / pitch).ceil() as usize;
    first.min(count)..end.min(count)
}

pub(super) fn control(
    tile: Div,
    id: impl Into<SharedString>,
    s: &State,
    action: Action,
    cx: &mut Cx,
) -> Button {
    let ticket = s.ticket;
    tile.id(ElementId::Name(id.into()))
        .cursor_pointer()
        .hover(|el| el.bg(rgba(0xffffff21)))
        .active(|el| el.opacity(0.82))
        .on_click(cx.listener(move |me, _, _, cx| {
            me.shelf_action(ticket, action, cx);
        }))
}

fn pager(mut d: Div, x: f32, y: f32, s: &State, id: &str, cx: &mut Cx) -> Div {
    let page = label(
        x - 100.,
        y + 18.,
        88.,
        format!("Стр. {}", s.number),
        14.,
        REG,
        INK,
    );
    d = d.child(page.text_align(TextAlign::Right));
    for (forward, name, left) in [(false, "left", x), (true, "right", x + 44.)] {
        let tile = rect(left, y, 36., 36.)
            .rounded(px(7.))
            .bg(rgba(0xffffff1c))
            .child(glyph(9., 18., name, 18., WHITE));
        d = if s.can_step(forward) {
            d.child(control(
                tile,
                format!("{id}-{name}"),
                s,
                Action::Step(forward),
                cx,
            ))
        } else {
            d.child(tile.opacity(0.35))
        };
    }
    d
}

fn summary(p: &badges::Page, profile: &Details, w: f32, top: f32) -> Option<Div> {
    if p.xp.is_empty() && p.remaining.is_empty() && p.percent.is_none() {
        return None;
    }
    let mut tile = rect(PAD, top, w, 80.).rounded(px(6.)).bg(rgba(CARD));
    let mut left = 16.;
    if let Some(level) = p.level.or(profile.level) {
        tile = tile.child(level_ring(left, 24., level));
        left += 48.;
    }
    let width = w - left - 18.;
    let compact = width < 465.;
    if !p.xp.is_empty() {
        tile = tile.child(label(
            left,
            if compact { 17. } else { 28. },
            width.min(205.),
            p.xp.clone(),
            16.,
            MED,
            WHITE,
        ));
    }
    let offset = if compact || p.xp.is_empty() { 0. } else { 205. };
    let label = label(
        left + offset,
        if compact { 40. } else { 28. },
        width - offset,
        p.remaining.clone(),
        14.,
        REG,
        INK,
    );
    tile = tile.child(if compact {
        label
    } else {
        label.text_align(TextAlign::Right)
    });
    if let Some(percent) = p.percent.filter(|n| *n <= 100) {
        let bar = rect(left, 56., width, 8.)
            .rounded(px(4.))
            .bg(rgba(0xffffff22));
        tile = tile.child(bar.when(percent > 0, |el| {
            el.child(
                rect(0., 0., width * f32::from(percent) / 100., 8.)
                    .rounded(px(4.))
                    .bg(rgb(0x75b8e4)),
            )
        }));
    }
    Some(tile)
}

fn badge_row(item: &badges::Item, i: usize, w: f32, top: f32) -> Div {
    let badge = &item.badge;
    let compact = w < 610.;
    let size = if compact { 64. } else { 80. };
    let x = size + 32.;
    let right = if compact { w - x - 18. } else { w - 229. };
    let text_w = if compact { right } else { right - x - 12. };
    let mut d = rect(PAD, top, w, 104.)
        .rounded(px(6.))
        .bg(rgba(CARD))
        .child(rect(14., (104. - size) / 2., size, size).child(badge_art(badge, i % 4, size)))
        .child(label(
            x,
            if compact {
                26.
            } else if badge.detail.is_empty() {
                52.
            } else {
                39.
            },
            text_w,
            badge.title.clone(),
            17.,
            MED,
            WHITE,
        ))
        .child(label(
            x,
            if compact { 50. } else { 65. },
            text_w,
            badge.detail.clone(),
            14.,
            REG,
            INK,
        ));
    if compact {
        let detail = [&item.xp, &item.unlocked]
            .into_iter()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ");
        d = d.child(label(x, 76., text_w, detail, 13., REG, BLUE));
    } else {
        d = d
            .child(
                label(
                    right,
                    if item.unlocked.is_empty() { 52. } else { 39. },
                    211.,
                    item.xp.clone(),
                    16.,
                    MED,
                    BLUE,
                )
                .text_align(TextAlign::Right),
            )
            .child(
                label(
                    right,
                    if item.xp.is_empty() { 52. } else { 65. },
                    211.,
                    item.unlocked.clone(),
                    13.,
                    REG,
                    INK,
                )
                .text_align(TextAlign::Right),
            );
    }
    d
}

fn sort_bar(s: &State, w: f32, y: f32, cx: &mut Cx) -> Div {
    let width = w.min(420.);
    let mut d = rect(PAD, y, width, 38.).rounded(px(7.)).bg(rgba(CARD));
    let cell = (width - 6.) / 3.;
    for (i, (sort, name)) in [
        (Sort::Time, "По времени"),
        (Sort::Recent, "За 2 недели"),
        (Sort::Name, "По алфавиту"),
    ]
    .into_iter()
    .enumerate()
    {
        let tile = rect(3. + i as f32 * cell, 3., cell, 32.)
            .rounded(px(5.))
            .child(
                label(
                    0.,
                    16.,
                    cell,
                    name,
                    14.,
                    REG,
                    if s.sort == sort { WHITE } else { INK },
                )
                .text_align(TextAlign::Center),
            );
        d = if s.sort == sort {
            d.child(tile.bg(rgba(0x9acbf437)))
        } else {
            d.child(control(
                tile,
                format!("profile-sort-{i}"),
                s,
                Action::Sort(sort),
                cx,
            ))
        };
    }
    d
}

pub(super) fn minutes(value: u32) -> String {
    if value < 60 {
        format!("{value} мин")
    } else {
        duration(value)
    }
}

fn game_row(g: &games::Item, s: &State, w: f32, y: f32, cx: &mut Cx) -> Button {
    let compact = w < 660.;
    let block = if compact { 183. } else { 154. };
    let right = w - 47.;
    let end = right - if compact { block } else { block * 2. };
    let mut d = rect(PAD, y, w, 77.)
        .bg(rgba(CARD))
        .rounded(px(6.))
        .child(rect(14., 17., 43., 43.).child(picture("", art::Kind::AppIcon(g.app), 43., 43., 7.)))
        .child(glyph(w - 29., 39., "right", 17., INK));
    let last = library::now().checked_sub(g.last).filter(|_| g.last != 0);
    let width = if g.minutes.is_none() && g.recent.is_none() {
        right
    } else {
        end
    } - 78.;
    d = d.child(label(
        72.,
        if last.is_some() { 27. } else { 39. },
        width,
        g.title.clone(),
        16.,
        MED,
        WHITE,
    ));
    if let Some(age) = last {
        let when = if age < 60 {
            "Только что".to_owned()
        } else {
            library::age(g.last)
        };
        d = d.child(label(
            72.,
            51.,
            width,
            format!("Последний запуск  ·  {when}"),
            13.,
            REG,
            INK,
        ));
    }
    for (n, title, sort, x, mid) in [
        (g.minutes, "Всего", Sort::Time, end, 26.),
        (g.recent, "За 2 недели", Sort::Recent, right - block, 51.),
    ] {
        let Some(n) = n else { continue };
        if compact && g.minutes.is_some() && g.recent.is_some() {
            let color = if s.sort == sort { BLUE } else { INK };
            d = d.child(
                label(
                    x,
                    mid,
                    block,
                    format!("{title}  ·  {}", minutes(n)),
                    13.,
                    REG,
                    color,
                )
                .text_align(TextAlign::Right),
            );
        } else {
            d = d.child(time_column(x, block, title, n, s.sort == sort));
        }
    }
    control(
        d,
        format!("shelf-game-{}", g.app),
        s,
        Action::Game(g.app),
        cx,
    )
}

fn time_column(x: f32, w: f32, title: &'static str, n: u32, highlight: bool) -> Div {
    rect(x, 0., w, 77.)
        .child(label(0., 25., w, title, 13., REG, INK).text_align(TextAlign::Right))
        .child(
            label(
                0.,
                51.,
                w,
                minutes(n),
                16.,
                MED,
                if highlight { BLUE } else { WHITE },
            )
            .text_align(TextAlign::Right),
        )
}

impl Launcher {
    pub(super) fn shelf_view(
        &self,
        page: Div,
        s: &State,
        profile: &Details,
        w: f32,
        h: f32,
        inset: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let frame = Columns::new(w).frame;
        let width = frame - 2. * PAD;
        let x = ((w - frame) / 2.).floor();
        let panel = profile.panel.unwrap_or(SURFACE);
        let tint = profile.accent.unwrap_or(0x7db5d9);
        let mut d = rect(x, 0., frame, h)
            .bg(rgba((panel << 8) | 0xec))
            .child(fade(frame, HEAD + inset, 100., (tint << 8) | 0x57, 0, 0.72))
            .child(profile_back("shelf-back", PAD, inset + 25., cx));
        let list = s.result.as_ref().and_then(|res| res.as_ref().ok());
        let games = s.kind == Kind::Games;
        let activity = s.kind == Kind::Activity;
        let title = match list {
            _ if s.reading.is_some() => "Руководство".into(),
            _ if s.kind == Kind::Guides => "Руководства".into(),
            _ if activity => "Активность".into(),
            Some(Data::Games(items)) if !items.is_empty() => format!("Игры  ·  {}", items.len()),
            _ if games => "Игры".into(),
            _ if s.kind == Kind::Reviews => "Обзоры".into(),
            _ => "Значки".into(),
        };
        let paged = s.reading.is_none() && (s.number > 1 || s.can_step(true));
        let left = PAD + BACK_SPACE;
        let space = frame - left - PAD - if paged { 186. } else { 0. };
        d = d
            .child(label(
                left,
                inset + 28.,
                space,
                profile.name.clone(),
                14.,
                REG,
                INK,
            ))
            .child(label(left, inset + 54., space, title, 22., MED, WHITE));
        if paged {
            d = pager(d, frame - PAD - 80., inset + 26., s, "shelf", cx);
        }
        let mut y = inset + HEAD;
        if let Some(reader) = &s.reading {
            let (body, end) = super::guides::reader(self, d, reader, s, width, y, h, cx);
            let depth = h.max(end + PAD);
            return (page.child(body.h(px(depth))), depth);
        }
        if games {
            let own = self.page == P::SteamProfile && self.rt.steam.id.is_some();
            if matches!(list, Some(Data::Games(items)) if items.len() > 1) {
                d = d.child(sort_bar(s, width - if own { 160. } else { 0. }, y, cx));
                if !own {
                    y += 52.;
                }
            }
            if own {
                let tile = rect(frame - PAD - 141., y, 141., 38.)
                    .rounded(px(7.))
                    .bg(rgba(0xffffff17))
                    .child(glyph(13., 19., "books-solid", 17., WHITE))
                    .child(label(39., 19., 98., "Библиотека", 14., REG, WHITE));
                d = d.child(control(tile, "shelf-library", s, Action::Library, cx));
                y += 52.;
            }
        }
        let start = y;
        let mut history = Vec::new();
        if activity {
            if s.number == 1 {
                (d, y) = super::activity::featured(self, d, s, profile, width, y, cx);
            }
            let allowed = self.profile_game_filter();
            history.extend(s.games().iter().filter(|row| {
                !profile.public.activity.iter().any(|g| g.app == row.app)
                    && allowed(row.app, &row.title)
            }));
            if !history.is_empty() || s.result.is_none() {
                d = d.child(label(PAD, y + 22., width, "История игр", 17., MED, WHITE));
                y += 46.;
            }
        }
        let (count, row) = match list {
            Some(Data::Badges(p)) => {
                if let Some(level) = summary(p, profile, width, y) {
                    d = d.child(level);
                    y += 96.;
                }
                (p.items.len(), 104.)
            }
            Some(Data::Guides(p)) => (p.items.len(), super::guides::HEIGHT),
            Some(Data::Reviews(p)) => (p.items.len(), 0.),
            Some(Data::Games(_)) if activity => (history.len(), 77.),
            Some(Data::Games(_)) => (s.games().len(), 77.),
            None if s.kind == Kind::Guides => (4, super::guides::HEIGHT),
            None if s.kind == Kind::Reviews => (4, 195.),
            None if activity => (3, 77.),
            None => (7, if games { 77. } else { 104. }),
        };
        if let Some(Err(message)) = s.result.as_ref() {
            d = d.child(empty(
                PAD,
                y,
                width,
                "steam",
                if activity {
                    "История игр недоступна"
                } else {
                    "Не удалось открыть страницу"
                },
                message,
            ));
            let tile = rect(PAD, y + 119., 136., 36.)
                .rounded(px(7.))
                .bg(rgba(0xffffff1c))
                .child(glyph(13., 18., "refresh", 16., WHITE))
                .child(label(39., 18., 93., "Повторить", 14., MED, WHITE));
            d = d.child(control(tile, "shelf-retry", s, Action::Retry, cx));
            y += 156.;
        } else if count == 0 && !(activity && y > start) {
            let (icon, message) = match s.kind {
                Kind::Activity => ("history", "Нет доступных запусков"),
                Kind::Games => ("game", "Нет доступных игр"),
                Kind::Guides => ("books-solid", "Нет доступных руководств"),
                Kind::Reviews => ("steam", "Нет доступных обзоров"),
                Kind::Badges => ("trophy", "Нет доступных значков"),
            };
            d = d.child(empty(
                PAD,
                y,
                width,
                icon,
                message,
                "Здесь видны только открытые данные Steam.",
            ));
            y += 105.;
        } else {
            if let Some(Data::Reviews(p)) = list {
                (d, y) = super::recommendations::rows(self, d, s, &p.items, width, y, h, cx);
            } else {
                for i in visible_rows(count, row, y, self.scroll, h) {
                    let top = y + i as f32 * (row + GAP);
                    d = match list {
                        Some(Data::Reviews(_)) => unreachable!(),
                        Some(Data::Guides(p)) => {
                            d.child(super::guides::card(self, &p.items[i], s, width, top, cx))
                        }
                        Some(Data::Badges(p)) => d.child(badge_row(&p.items[i], i, width, top)),
                        Some(Data::Games(_)) if activity => {
                            d.child(game_row(history[i], s, width, top, cx))
                        }
                        Some(Data::Games(_)) => d.child(game_row(&s.games()[i], s, width, top, cx)),
                        None => d.child(
                            loading_tile(width, row, 6., self.rt.decorations.showcase_motion)
                                .left(px(PAD))
                                .top(px(top)),
                        ),
                    };
                }
                y += count as f32 * (row + GAP);
            }
            if y > h && paged && list.is_some() {
                d = pager(d, frame - PAD - 80., y + GAP, s, "shelf-bottom", cx);
                y += 36. + GAP;
            }
        }
        let depth = h.max(y + PAD);
        (page.child(d.h(px(depth))), depth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn dense_shelf_covers_partly_visible_rows_and_bounds_image_requests() {
        for (n, row) in [(0, 104.), (24, 77.), (150, 104.)] {
            let (top, h) = (184., 600.);
            for scroll in [
                0.,
                top - 0.1,
                top + row - 0.1,
                top + row + GAP,
                5_521.,
                16_250.,
                20_000.,
            ] {
                let window = visible_rows(n, row, top, scroll, h);
                assert!(window.end <= n && window.len() <= 9);
                for i in 0..n {
                    let y = top + i as f32 * (row + GAP);
                    if y + row > scroll && y < scroll + h {
                        assert!(window.contains(&i));
                    }
                }
            }
        }
    }
}
