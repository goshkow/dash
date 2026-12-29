//! Row indices refer to the selected player's unfiltered achievement list.
use super::*;
use std::ops::Range;

const LIST_Y: f32 = 284.;
const ROW: f32 = 96.;

fn in_filter(earned: bool, filter: usize) -> bool {
    match filter {
        1 => earned,
        2 => !earned,
        _ => true,
    }
}

fn visible_rows(scroll: f32, height: f32) -> Range<usize> {
    let first = ((scroll - LIST_Y) / ROW).floor() as usize;
    let end = ((scroll + height - LIST_Y) / ROW).ceil() as usize;
    first.saturating_sub(1)..end.saturating_add(1)
}

pub(crate) fn progress(
    known: Option<(u32, u32)>,
    earned: usize,
    total: usize,
) -> Option<(u32, u32)> {
    // Imported library summaries may include more achievements than the local cache.
    known
        .filter(|&(got, all)| {
            all > 0
                && got <= all
                && got as usize >= earned
                && (all - got) as usize >= total.saturating_sub(earned)
        })
        .or_else(|| (total > 0).then_some((earned as u32, total as u32)))
}

pub(crate) fn secret(award: &Award) -> bool {
    !award.earned
        && (award.name == "Скрытое достижение"
            || award.name.eq_ignore_ascii_case("Hidden Achievement")
            || award.name.eq_ignore_ascii_case("Secret Achievement"))
}

pub(crate) fn rarity(value: f64) -> Option<String> {
    if !(0.0..=100.0).contains(&value) {
        return None;
    }
    let percent = if value > 0. && value < 0.1 {
        "< 0,1".into()
    } else {
        format!("{value:.1}")
            .replace('.', ",")
            .trim_end_matches(",0")
            .to_owned()
    };
    Some(format!("{percent}% игроков"))
}

pub(crate) fn unlocked(stamp: u32) -> Option<String> {
    let date = jiff::Timestamp::from_second(i64::from(stamp))
        .ok()?
        .to_zoned(jiff::tz::TimeZone::system());
    // Exclude sentinel values and invalid dates, never show an invented unlock time.
    (date.year() >= 2003 && u64::from(stamp) <= library::now()).then(|| {
        format!(
            "{:02}.{:02}.{}   {:02}:{:02}",
            date.day(),
            date.month(),
            date.year(),
            date.hour(),
            date.minute()
        )
    })
}

fn summary(
    game: &Game,
    w: f32,
    count: Option<(u32, u32)>,
    xp: Option<(u32, u32)>,
    pending: bool,
) -> Div {
    let (text, fraction) = match count {
        Some((got, all)) => (format!("Открыто {got} из {all}"), got as f32 / all as f32),
        None if pending => ("Получаем достижения…".to_owned(), 0.),
        None => ("Прогресс недоступен".to_owned(), 0.),
    };
    let text = match xp {
        Some((got, total)) => format!("{text}   ·   {got} / {total} XP"),
        None => text,
    };
    let complete = count.is_some_and(|(got, all)| got == all);
    let color = if complete { GREEN } else { 0x9bcfff };
    let left = 96.;
    let width = w - left - 22.;
    panel(0., 100., w, 110., 15.)
        .child(rect(15., 13., 61., 83.).child(picture(
            game.library_art(Cover),
            Cover,
            61.,
            83.,
            8.,
        )))
        .child(label(
            left,
            31.,
            width - 95.,
            game.title.clone(),
            20.,
            BOLD,
            WHITE,
        ))
        .child(label(left, 60., width, text, 15., REG, SOFT))
        .when(count.is_some(), |d| {
            let percent = if complete {
                100
            } else {
                (fraction * 100.).floor() as u32
            };
            d.child(
                label(w - 118., 37., 96., format!("{percent}%"), 25., BOLD, color)
                    .text_align(TextAlign::Right),
            )
        })
        .child(
            rect(left, 80., width, 6.)
                .bg(rgb(0x424244))
                .rounded_full()
                .when(fraction > 0., |d| {
                    d.child(
                        rect(0., 0., width * fraction, 6.)
                            .rounded_full()
                            .bg(rgb(color)),
                    )
                }),
        )
}

impl Launcher {
    pub(super) fn awards_page(&self, i: usize, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let mut d = rect(0., 0., w, h)
            .child(btn(
                "awards-back",
                0.,
                40.,
                40.,
                40.,
                "",
                "back",
                A::Back,
                cx,
            ))
            .child(label(
                56.,
                59.,
                w - 56.,
                "Достижения",
                if w < 670. { 24. } else { 29. },
                BOLD,
                WHITE,
            ));
        let Some(game) = self.games.get(i).filter(|g| self.visible(g)) else {
            return (
                d.child(label(
                    0.,
                    127.,
                    w,
                    "Игра недоступна в этой библиотеке",
                    16.,
                    REG,
                    MUTED,
                )),
                h,
            );
        };
        let epic = self.epic_awards_selected(i);
        if let Some((slot, store, name, multiple)) = self.active_award_player(i) {
            let width = (w - 265.).clamp(115., 225.);
            let chip = rect(w - width, 40., width, 40.)
                .bg(rgb(PANEL))
                .rounded(px(11.))
                .child(glyph(
                    14.,
                    20.,
                    if store == Store::Epic {
                        "epic"
                    } else {
                        "steam"
                    },
                    17.,
                    SOFT,
                ))
                .child(label(
                    40.,
                    20.,
                    width - if multiple { 80. } else { 51. },
                    name,
                    15.,
                    MED,
                    WHITE,
                ));
            d = if multiple {
                d.child(
                    click(
                        "award-player",
                        chip.child(glyph(width - 29., 20., "right", 16., SOFT)),
                        A::Ui(Cmd::AwardPlayer(game.steam, slot)),
                        cx,
                    )
                    .hover(|s| s.bg(rgb(HOVER))),
                )
            } else {
                d.child(chip)
            };
        }
        let list = self.active_awards(i);
        let earned = list.iter().filter(|a| a.earned).count();
        let counts = [list.len(), earned, list.len() - earned];
        let filter = self.studio.award_filter;
        let count = counts.get(filter).copied().unwrap_or(list.len());
        let known = progress(self.active_trophies(i), earned, list.len());
        let pending = self.active_awards_pending(i);
        let full = h.max(LIST_Y + ROW * count as f32 + 28.);
        if self.scroll < LIST_Y {
            d = d.child(summary(game, w, known, self.epic_xp_total(i), pending));
            let mut x = 0.;
            for (slot, (name, base)) in [("Все", 66.), ("Открытые", 110.), ("Закрытые", 110.)]
                .into_iter()
                .enumerate()
            {
                let n = counts[slot];
                let width = base + (n.to_string().len() as f32 * 8.);
                d = d.child(chip(
                    format!("award-group-{slot}"),
                    x,
                    229.,
                    width,
                    &format!("{name}  {n}"),
                    filter == slot,
                    A::AwardFilter(slot),
                    cx,
                ));
                x += width + 9.;
            }
            let source = if pending {
                "Обновление…".into()
            } else if let Some((_, total)) = known.filter(|&(_, total)| total as usize > list.len())
            {
                format!("Описаний {} из {total}", list.len())
            } else {
                String::new()
            };
            if w - x >= 145. {
                d = d.child(
                    label(x, 247., w - x, source, 14., REG, MUTED).text_align(TextAlign::Right),
                );
            }
        }
        if count == 0 {
            let message = match filter {
                _ if pending && list.is_empty() => "Получаем достижения…",
                _ if list.is_empty() => self
                    .active_awards_error(i)
                    .unwrap_or("Описания достижений пока недоступны"),
                1 => "Пока нет открытых достижений",
                2 if known.is_some_and(|(a, b)| a == b) => "Все достижения открыты",
                _ => "В этой группе нет достижений",
            };
            d = d.child(
                panel(0., LIST_Y, w, 100., 12.)
                    .child(glyph(20., 50., "trophy", 23., MUTED))
                    .child(label(58., 50., w - 72., message, 16., MED, SOFT)),
            );
            return (d, h.max(LIST_Y + 128.));
        }

        let range = visible_rows(self.scroll, h);
        let mut icons = Vec::new();
        for (position, (n, award)) in list
            .iter()
            .enumerate()
            .filter(|(_, a)| in_filter(a.earned, filter))
            .enumerate()
            .skip(range.start)
            .take(range.len())
        {
            let y = LIST_Y + position as f32 * ROW;
            let hidden = secret(award);
            if !epic && !hidden && award.image.is_none() && award.remote.is_some() {
                icons.push(n);
            }
            let wide = w >= 800.;
            let left = if wide { 95. } else { 80. };
            let status = if wide { w - 214. } else { w - 163. };
            let width = status - left - 14.;
            let side = if wide { 58. } else { 50. };
            let badge = rect(15., (86. - side) * 0.5, side, side)
                .rounded(px(9.))
                .bg(rgb(HOVER));
            let badge = if hidden {
                badge.child(glyph(side * 0.5 - 11., side * 0.5, "lock", 22., MUTED))
            } else if epic {
                if let Some(image) = award
                    .remote
                    .as_deref()
                    .and_then(|url| art::epic_badge(url, side))
                {
                    badge.child(image)
                } else {
                    badge.child(glyph(
                        side * 0.5 - 11.,
                        side * 0.5,
                        "trophy",
                        22.,
                        if award.earned { 0xffd694 } else { MUTED },
                    ))
                }
            } else if self.demo && n < 8 && game.key == "arc" {
                badge.child(art::framed(
                    img(format!("arc/badge{n}.jpg")),
                    side,
                    side,
                    9.,
                ))
            } else if let Some(path) = &award.image {
                badge.child(art::framed(img(path.clone()), side, side, 9.))
            } else {
                badge.child(glyph(side * 0.5 - 11., side * 0.5, "trophy", 22., MUTED))
            };
            let class = if award.earned {
                "Открыто"
            } else {
                "Закрыто"
            };
            let color = if award.earned { GREEN } else { MUTED };
            let time = self.active_award_time(i, n).and_then(unlocked);
            let xp = if hidden { None } else { self.epic_xp(i, n) };
            let class = xp.map_or_else(|| class.to_string(), |xp| format!("{class}  ·  {xp} XP"));
            let extra = if hidden {
                None
            } else {
                time.or_else(|| award.percent.and_then(rarity))
            };
            let description = if hidden {
                "Условия появятся после открытия"
            } else {
                award.description.trim()
            };
            let mut tile = rect(0., y, w, 86.)
                .rounded(px(12.))
                .bg(rgb(PANEL))
                .child(badge.when(!award.earned && !hidden, |b| b.opacity(0.64)))
                .child(label(
                    left,
                    if description.is_empty() { 43. } else { 25. },
                    width,
                    award.name.clone(),
                    16.,
                    MED,
                    WHITE,
                ))
                .child(rect(status - 2., 19., 1., 48.).bg(rgb(EDGE)))
                .child(
                    row()
                        .absolute()
                        .left(px(status + 16.))
                        .top(px(if extra.is_some() { 20. } else { 33. }))
                        .gap(px(7.))
                        .child(icon(
                            if award.earned { "check" } else { "lock" },
                            15.,
                            color,
                        ))
                        .child(font(class, 14., MED, color)),
                );
            if let Some(extra) = extra {
                tile = tile.child(label(
                    status + 16.,
                    57.,
                    w - status - 21.,
                    extra,
                    13.,
                    REG,
                    SOFT,
                ));
            }
            if !description.is_empty() {
                tile = tile.child(
                    rect(left, 39., width, 39.)
                        .overflow_hidden()
                        .line_clamp(2)
                        .text_size(px(14.))
                        .line_height(px(19.))
                        .text_color(rgb(SOFT))
                        .child(display_text(description.to_string())),
                );
            }
            d = if hidden || (!epic && self.demo && n >= steam_data::achievements(game.key).len()) {
                d.child(tile)
            } else {
                d.child(
                    click(format!("award-{i}-{n}"), tile, A::Show(D::Trophy(i, n)), cx)
                        .hover(|style| style.bg(rgb(HOVER))),
                )
            };
        }
        if !icons.is_empty() {
            self.load_award_rows(i, icons, cx);
        }
        (d, full)
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_awards(&mut self) {
        if !self.demo {
            return;
        }
        let Some(i) = self.games.iter().position(|g| g.key == "arc") else {
            return;
        };
        let details = [
            "Верните на базу найденное снаряжение.",
            "Побывайте в разных районах поверхности.",
            "Найдите редкие ресурсы и успешно эвакуируйтесь вместе с отрядом.",
            "Уничтожьте три цели одним выстрелом.",
            "Остановите разведывательный дрон до вызова подкрепления.",
            "Доберитесь до последнего лифта.",
            "Завершите первое испытание рейдеров.",
            "",
        ];
        let game = &mut self.games[i];
        game.awards = steam_data::achievements(game.key)
            .iter()
            .zip(details)
            .enumerate()
            .map(|(n, (name, desc))| Award {
                name: if n == 7 {
                    "Скрытое достижение"
                } else {
                    name
                }
                .to_string(),
                earned: n < 4,
                description: desc.into(),
                percent: Some([82.4, 58.9, 21.3, 5.2, 18.5, 12.9, 8.6, 2.4][n]),
                image: None,
                remote: None,
            })
            .collect();
        game.trophies = Some((4, game.awards.len() as u32));
        self.goto(P::Awards(i));
    }
}

#[cfg(test)]
mod tests {
    use super::{in_filter, progress, rarity, visible_rows, LIST_Y, ROW};

    #[test]
    fn partial_cache_preserves_valid_library_total() {
        assert_eq!(progress(Some((38, 96)), 4, 10), Some((38, 96)));
        assert_eq!(progress(Some((3, 5)), 4, 10), Some((4, 10)));
        assert_eq!(progress(None, 0, 0), None);
        assert_eq!(rarity(0.01).as_deref(), Some("< 0,1% игроков"));
        assert_eq!(rarity(62.5).as_deref(), Some("62,5% игроков"));
        assert_eq!(rarity(f64::NAN), None);
    }

    #[test]
    fn filtered_rows_keep_actual_dialog_indexes_and_bounded_overscan() {
        let results = [true, false, false, true, true, false];
        let indices = |filter| {
            results
                .iter()
                .enumerate()
                .filter_map(|(i, &got)| in_filter(got, filter).then_some(i))
                .collect::<Vec<_>>()
        };
        assert_eq!(indices(0), [0, 1, 2, 3, 4, 5]);
        assert_eq!(indices(1), [0, 3, 4]);
        assert_eq!(indices(2), [1, 2, 5]);
        assert_eq!(visible_rows(LIST_Y + ROW * 2000., ROW * 4.), 1999..2005);
        assert_eq!(visible_rows(0., 480.).start, 0);
    }

    #[cfg(feature = "previews")]
    #[gpui::test]
    fn demo_award_filters_reset_scroll_and_list_height(cx: &mut gpui::TestAppContext) {
        use crate::{Launcher, A, P};
        use gpui::prelude::*;
        let owner = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        owner.update(cx, |app, cx| {
            app.preview_awards();
            let P::Awards(i) = app.page else {
                panic!("preview must open awards")
            };
            let (_, all) = app.awards_page(i, 610., 500., cx);
            app.scroll = 180.;
            app.target = 340.;
            app.act(A::AwardFilter(1), cx);
            assert_eq!((app.scroll, app.target), (0., 0.));
            let (_, earned) = app.awards_page(i, 610., 500., cx);
            assert_eq!(all - earned, 4. * ROW);
        });
    }
}
