//! Personal progress between the focused game and the store description.
use super::*;
use crate::view::awards as desktop;

const GOLD: u32 = 0xffd48c;

fn last_played(g: &Game, playing: bool) -> Option<String> {
    if playing {
        return Some("Сейчас в игре".into());
    }
    if g.stamp != 0 {
        let age = library::now().checked_sub(g.stamp)?;
        return Some(if age < 60 {
            "Только что".into()
        } else {
            library::age(g.stamp)
        });
    }
    (!g.last.is_empty() && g.last != "Нет запусков").then(|| g.last.clone())
}

fn stat(x: f32, y: f32, w: f32, title: &str, value: String, s: f32) -> Div {
    rect(x, y, w, 90. * s)
        .child(label(
            0.,
            12. * s,
            w,
            title.to_owned(),
            19. * s,
            MED,
            SILVER,
        ))
        .child(label(0., 58. * s, w, value, 36. * s, MED, WHITE))
}

pub(super) fn completion(side: f32, earned: u32, total: u32) -> Div {
    let percent = u64::from(earned) * 100 / u64::from(total);
    rect(0., 0., side, side)
        .flex()
        .items_center()
        .justify_center()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    for (fraction, color) in [(1., 0x343946), (earned as f32 / total as f32, GOLD)]
                    {
                        if fraction == 0. {
                            continue;
                        }
                        let mut path = PathBuilder::stroke(px(side * 0.055));
                        let steps = (fraction * 120.).ceil() as usize;
                        for n in 0..=steps {
                            let angle = std::f32::consts::TAU * fraction * n as f32 / steps as f32;
                            let pt = point(
                                bounds.origin.x + px(side * (0.5 + 0.46 * angle.sin())),
                                bounds.origin.y + px(side * (0.5 - 0.46 * angle.cos())),
                            );
                            if n == 0 {
                                path.move_to(pt)
                            } else {
                                path.line_to(pt)
                            }
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, rgb(color));
                        }
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .child(font(format!("{percent}%"), side * 0.24, MED, WHITE))
}

// Show the most recently timed unlock and a distinct rare unlock. Untimed
// records can still appear by name, without claiming a particular chronology.
fn highlights(rows: &[Award], time: impl Fn(usize) -> Option<u32>) -> [Option<usize>; 2] {
    let earned = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.earned && !row.name.trim().is_empty());
    let latest = earned
        .clone()
        .filter_map(|(i, _)| Some((time(i)?, i)))
        .max()
        .map(|(_, i)| i);
    let mut picks = [latest, None];
    for slot in 0..2 {
        if picks[slot].is_none() {
            let rarest = earned
                .clone()
                .filter(|(i, _)| !picks.contains(&Some(*i)))
                .min_by(|(_, a), (_, b)| {
                    let percent = |a: &Award| {
                        a.percent
                            .filter(|p| (0.0..=100.0).contains(p))
                            .unwrap_or(101.)
                    };
                    percent(a).total_cmp(&percent(b))
                });
            picks[slot] = rarest.map(|(i, _)| i);
        }
    }
    picks
}

impl Launcher {
    pub(super) fn couch_personal(&self, l: Layout, card: &ProductCard, cx: &mut Cx) -> Div {
        let i = card.index;
        let g = &self.games[i];
        let Layout { w, h, pad, .. } = l;
        let s = l.scale.min(w / 1120.).min(h / 690.);
        let width = w - 2. * pad;
        let mut view = rect(0., 0., w, h).overflow_hidden();
        let mut platform = row().gap(px(12. * s));
        for store in g.platforms() {
            platform = platform
                .child(icon(store.icon(), 23. * s, WHITE))
                .child(font(store.label(), 18. * s, MED, WHITE));
        }
        if let Some(supported) = self.couch_controller(i) {
            platform = platform.child(controller_icon(supported, 26. * s));
        }
        if g.favorite {
            platform = platform.child(icon("heart_on", 19. * s, WHITE));
        }
        view = view.child(
            rect(pad, 34. * s, width, 48. * s)
                .flex()
                .items_center()
                .justify_between()
                .child(Self::couch_product_heading(
                    Layout { scale: s, ..l },
                    "Мой прогресс",
                ))
                .child(platform),
        );

        let stats = [
            ("Время в игре", play_time(g.time)),
            ("За 14 дней", play_time(g.recent)),
            ("Последний запуск", last_played(g, self.is_playing(g))),
        ];
        let played = stats.iter().any(|(_, v)| v.is_some());
        let mark_h = 130. * s;
        let mark_y = h * 0.385 - mark_h;
        view = view.child(
            shelf::library_mark(g, width * 0.5, mark_h, s, cx)
                .left(px(pad))
                .top(px(mark_y)),
        );
        let cell = (width / 3.).min(305. * s);
        let mut x = pad;
        for (title, value) in stats {
            if let Some(value) = value {
                view = view.child(stat(x, h * 0.45, cell - 12. * s, title, value, s));
                x += cell;
            }
        }
        if !played {
            view = view.child(label(
                pad,
                h * 0.49,
                width,
                "Время в игре пока не записано",
                22. * s,
                MED,
                SILVER,
            ));
        }
        let top = h * 0.615;
        let mid = (top + h - 110. * s) / 2.;
        let mut strip = rect(pad, mid - 54. * s, width, 108. * s);
        let mut start = 0.;
        if self.has_couch_awards(i) {
            let rows = self.active_awards(i);
            let earned = rows.iter().filter(|a| a.earned).count();
            let progress = desktop::progress(self.active_trophies(i), earned, rows.len());
            let mut summary = rect(0., 0., width / 3., 108. * s);
            let (left, text) = if let Some((won, total)) = progress {
                summary = summary.child(completion(108. * s, won, total));
                (132. * s, format!("Открыто {won} из {total}"))
            } else {
                let status = if self.active_awards_pending(i) {
                    "Обновление…"
                } else {
                    "Нет данных"
                };
                (0., status.into())
            };
            let summary = summary
                .child(
                    rect(left, 15. * s, width / 3. - left, 36. * s)
                        .flex()
                        .items_center()
                        .gap(px(10. * s))
                        .child(cap(Pad::Back, self.couch_hints(), s, false))
                        .child(font("Достижения", 22. * s, MED, WHITE)),
                )
                .child(label(
                    left,
                    74. * s,
                    width / 3. - left,
                    text,
                    19. * s,
                    REG,
                    SILVER,
                ));
            strip = strip.child(control(
                format!("tv-progress-{}", card.ticket),
                summary,
                Press::Product(card.page_token, Pad::Back, None),
                cx,
            ));
            start = width / 3.;
            let picks = highlights(rows, |n| self.active_award_time(i, n));
            let epic = self.epic_awards_selected(i);
            if !epic && !self.rt.prefs.private.contains(&g.uid) {
                self.load_award_rows(
                    i,
                    picks
                        .into_iter()
                        .flatten()
                        .filter(|&n| rows[n].image.is_none() && rows[n].remote.is_some()),
                    cx,
                );
            }
            for (slot, n) in picks.into_iter().flatten().enumerate() {
                let a = &rows[n];
                let side = 76. * s;
                let left = start + side + 18. * s;
                let available = (width / 3. - side - 32. * s).max(0.);
                let note = (slot == 0)
                    .then(|| self.active_award_time(i, n))
                    .flatten()
                    .and_then(desktop::unlocked)
                    .or_else(|| a.percent.and_then(desktop::rarity))
                    .unwrap_or_else(|| "Открыто".into());
                strip = strip
                    .child(rect(start, 16. * s, side, side).child(awards::badge(
                        a,
                        side,
                        epic,
                        (self.demo && g.key == "arc").then_some(n),
                    )))
                    .child(label(
                        left,
                        39. * s,
                        available,
                        a.name.clone(),
                        21. * s,
                        MED,
                        WHITE,
                    ))
                    .child(label(left, 72. * s, available, note, 17. * s, REG, SILVER));
                start += width / 3.;
            }
        }
        if start < width - 1. {
            let sessions = self.rt.prefs.played.get(&g.uid).filter(|p| p.sessions > 0);
            let extra = [
                ("Сеансов в DASH", sessions.map(|p| p.sessions.to_string())),
                (
                    "Самый долгий сеанс",
                    sessions
                        .and_then(|p| u32::try_from(p.longest / 60).ok())
                        .and_then(play_time),
                ),
                (
                    "На диске",
                    (g.installed() && g.gb > 0).then(|| format!("{} ГБ", g.gb)),
                ),
            ];
            for (title, value) in extra {
                if let Some(value) = value {
                    strip = strip.child(stat(start, 13. * s, width / 3., title, value, s));
                    start += width / 3.;
                    if start >= width - 1. {
                        break;
                    }
                }
            }
        }
        if start > 0. {
            view = view
                .child(rect(pad, top, width, 1.).bg(rgba(0xffffff29)))
                .child(strip);
        }
        view.child(self.couch_product_footer(l, card, true, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn award(name: &str, earned: bool, percent: f64) -> Award {
        Award {
            name: name.into(),
            description: String::new(),
            earned,
            percent: Some(percent),
            remote: None,
            image: None,
        }
    }

    #[::core::prelude::v1::test]
    fn highlights_show_only_earned_rows_and_keep_the_latest_and_rarest_distinct() {
        let rows = [
            award("Secret Achievement", false, 0.1),
            award("Common", true, 80.),
            award("Rare", true, 1.),
            award("Unknown", true, f64::NAN),
        ];
        assert_eq!(highlights(&rows, |_| None), [Some(2), Some(1)]);
        assert_eq!(highlights(&rows, |n| Some(n as u32)), [Some(3), Some(2)]);
        assert_eq!(highlights(&rows[..2], |_| None), [Some(1), None]);
        assert_eq!(highlights(&rows[..1], |_| None), [None, None]);
    }

    #[::core::prelude::v1::test]
    fn missing_and_invalid_last_play_times_are_not_zero_minute_sessions() {
        let mut game = crate::fixtures::library().remove(0);
        game.stamp = 0;
        game.last = "Нет запусков".into();
        assert_eq!(last_played(&game, false), None);
        game.stamp = u64::MAX;
        assert_eq!(last_played(&game, false), None);
        assert_eq!(last_played(&game, true).as_deref(), Some("Сейчас в игре"));
    }
}
