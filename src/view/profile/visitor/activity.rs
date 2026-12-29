use super::shelves::{control, minutes, PAD};
use super::*;
use crate::profile::community::Activity;
use crate::profile::shelves::{Action, Kind, State};

fn activity_art(item: &Activity, w: f32, h: f32) -> Div {
    #[cfg(feature = "previews")]
    if item.image.is_empty() {
        let key = match item.app {
            1091500 => "cyberpunk",
            367520 => "hollow-knight",
            _ => "rdr2",
        };
        return rect(0., 0., w, h).child(picture(key, Small, w, h, 4.));
    }
    artwork(&item.image, w, h, false)
}

// Steam places the game badge next to achievements and wraps icons below
// the progress meter when the badge occupies part of the row.
fn progress(
    game: &Activity,
    badge: Option<&Badge>,
    w: f32,
    panel: u32,
    owner: u64,
    cx: &mut Cx,
) -> (Div, f32) {
    let progress = game
        .progress
        .filter(|(earned, total)| *total != 0 && earned <= total);
    if progress.is_none() && badge.is_none() {
        return (div(), 0.);
    }
    let stacked = progress.is_some() && badge.is_some() && w < 535.;
    let right = if stacked || progress.is_none() {
        0.
    } else {
        w - 295.
    };
    let width = if badge.is_none() || stacked {
        w - 22.
    } else {
        right - 35.
    };
    let icons = game.achievements.len().min(5);
    let more = progress.map_or(0, |(n, _)| n.saturating_sub(icons as u32));
    let count = icons + usize::from(more > 0);
    let wrapped = icons > 0 && (badge.is_some() || width - 37. * (count as f32) < 205.);
    let progress_h: f32 = if wrapped { 74. } else { 34. };
    let bh = if progress.is_none() || stacked {
        50.
    } else {
        progress_h.max(50_f32)
    };
    let height = if stacked {
        progress_h + 10. + bh
    } else if badge.is_some() {
        bh
    } else {
        progress_h
    };
    let mut bar = rect(10., 85., w, height + 19.)
        .bg(rgb(panel))
        .rounded(px(5.));
    if let Some((earned, total)) = progress {
        let icon_w = if icons > 0 && !wrapped {
            37. * count as f32 + 8.
        } else {
            0.
        };
        let track_w = width - icon_w;
        let y = if stacked {
            9.
        } else {
            9. + (height - progress_h) / 2.
        };
        let rare = !game.rare.is_empty() && track_w >= 300.;
        let meter = rect(11., y + 22., track_w, 12.)
            .rounded(px(5.))
            .bg(rgba(0x00000066));
        bar = bar
            .child(label(
                13.,
                y + 8.,
                track_w - if rare { 108. } else { 2. },
                format!("Достижения: {earned} из {total}"),
                13.,
                REG,
                WHITE,
            ))
            .child(
                meter.child(
                    rect(2., 2., (track_w - 4.) * earned as f32 / total as f32, 8.)
                        .rounded(px(4.))
                        .bg(rgb(if earned == total { 0x8db443 } else { 0x6a8fb6 })),
                ),
            );
        if rare {
            bar = bar.child(
                label(
                    11. + track_w - 104.,
                    y + 8.,
                    104.,
                    game.rare.clone(),
                    12.,
                    REG,
                    0x9acbf4,
                )
                .text_align(TextAlign::Right),
            );
        }
        if icons > 0 {
            let x = if wrapped {
                11.
            } else {
                w - 11. - 37. * count as f32 + 5.
            };
            let y = if wrapped { y + 42. } else { y + 1. };
            for (i, url) in game.achievements.iter().take(icons).enumerate() {
                bar = bar.child(
                    rect(x + 37. * i as f32, y, 32., 32.).child(artwork(url, 32., 32., true)),
                );
            }
            if more > 0 {
                bar = bar.child(
                    rect(x + 37. * icons as f32, y, 32., 32.)
                        .rounded(px(4.))
                        .bg(rgb(0x222223))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(font(
                            format!("+{more}"),
                            if more < 100 { 12. } else { 10. },
                            REG,
                            WHITE,
                        )),
                );
            }
        }
    }
    if let Some(badge) = badge {
        let tile = badge_card(
            badge,
            11. + right,
            9. + height - bh,
            (w - 22.).min(284.),
            bh,
            36.,
        );
        bar = bar.child(sidebar::shelf_link(
            tile,
            format!("activity-badge-{}", game.app),
            owner,
            Kind::Badges,
            cx,
        ));
    }
    (bar, height + 28.)
}

fn game_row(
    game: &Activity,
    badge: Option<&Badge>,
    w: f32,
    y: f32,
    panel: u32,
    owner: u64,
    cx: &mut Cx,
) -> (Button, f32) {
    let tw = ((w - 20.) * 0.33).min(184.);
    let x = tw + 18.;
    let width = w - x - 10.;
    let (progress, extra) = progress(game, badge, w - 20., panel, owner, cx);
    let height = 85. + extra;
    let card = rect(0., y, w, height)
        .rounded(px(6.))
        .bg(rgba(CARD))
        .child(rect(10., 8., tw, 69.).child(activity_art(game, tw, 69.)))
        .child(label(x, 26., width, game.title.clone(), 14., REG, WHITE))
        .child(
            label(
                x,
                if game.last_played.is_empty() {
                    68.
                } else {
                    51.
                },
                width,
                game.playtime.clone(),
                13.,
                REG,
                INK,
            )
            .text_align(TextAlign::Right),
        )
        .child(
            label(x, 68., width, game.last_played.clone(), 13., REG, INK)
                .text_align(TextAlign::Right),
        )
        .child(progress);
    let btn = anchored_click(
        format!("friend-recent-{}", game.app),
        card,
        A::Ui(Cmd::Product(crate::studio::Product::Steam(game.app))),
        cx,
        Some([10., 8., tw, 69.]),
    )
    .hover(|s| s.bg(rgba(0x00000066)));
    (btn, height + 21.)
}

// Keep Community's own captions when playtime or dates are hidden in the
// session response. A missing value is never displayed as zero minutes.
fn captions(
    game: &Activity,
    info: Option<&crate::profile::games::Item>,
) -> (String, String, String) {
    let total = info.and_then(|g| g.minutes).map_or_else(
        || game.playtime.clone(),
        |m| format!("Всего  ·  {}", minutes(m)),
    );
    let recent = info
        .and_then(|g| g.recent)
        .map_or_else(String::new, |m| format!("За 2 недели  ·  {}", minutes(m)));
    let last = if !game.last_played.is_empty() {
        game.last_played.clone()
    } else if let Some(time) = info
        .map(|g| g.last)
        .filter(|&t| t > 0 && t <= library::now())
    {
        format!("Последний запуск  ·  {}", library::age(time))
    } else {
        String::new()
    };
    (total, recent, last)
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn activity_captions_keep_unknown_times_distinct_from_zero() {
    let game = Activity {
        playtime: "74 ч. всего".into(),
        last_played: "Сегодня".into(),
        ..Default::default()
    };
    let mut info = crate::profile::games::Item::default();
    assert_eq!(captions(&game, None), captions(&game, Some(&info)));
    let (total, recent, last) = captions(&game, Some(&info));
    assert_eq!(
        (total.as_str(), recent.as_str(), last.as_str()),
        ("74 ч. всего", "", "Сегодня")
    );
    info.minutes = Some(61);
    info.recent = Some(0);
    let (total, recent, _) = captions(&game, Some(&info));
    assert_eq!(total, "Всего  ·  1 ч 1 мин");
    assert_eq!(recent, "За 2 недели  ·  0 мин");
}

pub(super) fn featured(
    me: &Launcher,
    mut d: Div,
    s: &State,
    data: &Details,
    w: f32,
    mut y: f32,
    cx: &mut Cx,
) -> (Div, f32) {
    let Some(owner) = me.profile_id() else {
        return (d, y);
    };
    let p = &data.public;
    let allowed = me.profile_game_filter();
    let visible = |g: &&Activity| allowed(g.app, &g.title);
    let games = p.activity.iter().filter(visible).collect::<Vec<_>>();
    if games.is_empty() {
        return (d, y);
    }
    let summary =
        !s.activity_filtered && games.len() == p.activity.len() && !p.fortnight.is_empty();
    let stack = summary && w < 420.;
    d = d.child(label(
        PAD,
        y + 13.,
        w - 4.,
        "Недавние игры",
        17.,
        MED,
        WHITE,
    ));
    if summary {
        let x = if stack { 0. } else { 162. };
        let text = label(
            PAD + x,
            y + if stack { 37. } else { 13. },
            w - x,
            p.fortnight.clone(),
            16.,
            REG,
            0x8dd3ff,
        );
        d = d.child(if stack {
            text
        } else {
            text.text_align(TextAlign::Right)
        });
    }
    y += if stack { 60. } else { 36. };
    let compact = w < 650.;
    let tw = (w * 0.31).min(184.);
    let th = tw * 69. / 184.;
    let x = tw + 24.;
    let column = if compact { 0. } else { 203. };
    for game in games {
        let info = s
            .games()
            .iter()
            .find(|row| row.app == game.app && allowed(row.app, &row.title));
        let (total, recent, last) = captions(game, info);
        let badge = game
            .badge
            .and_then(|i| p.badges.get(i))
            .filter(|b| visible_badge(b, &allowed));
        let (meter, extra) = progress(
            game,
            badge,
            w - 20.,
            data.panel.unwrap_or(SURFACE),
            owner,
            cx,
        );
        let has_time = !total.is_empty() || !recent.is_empty();
        let height = 88. + if compact && has_time { 32. } else { 0. };
        let width = w - x - 36. - if has_time { column } else { 0. };
        let mut tile = rect(PAD, y, w, height + extra)
            .rounded(px(7.))
            .bg(rgba(CARD))
            .child(rect(10., (88. - th) / 2., tw, th).child(activity_art(game, tw, th)))
            .child(label(
                x,
                if last.is_empty() { 44. } else { 31. },
                width,
                game.title.clone(),
                17.,
                MED,
                WHITE,
            ))
            .child(label(x, 58., width, last, 13., REG, INK))
            .child(glyph(w - 26., 44., "right", 17., INK))
            .child(meter.top(px(height)));
        if has_time {
            let both = !total.is_empty() && !recent.is_empty();
            let space = if compact {
                (w - 24.) / if both { 2. } else { 1. }
            } else {
                column
            };
            for (i, (text, color)) in [(total, INK), (recent, 0x8dd3ff)].into_iter().enumerate() {
                if text.is_empty() {
                    continue;
                }
                let right = i == 1 && both;
                let left = if compact {
                    12. + if right { space } else { 0. }
                } else {
                    w - column - 38.
                };
                let mid = if compact {
                    99.
                } else if both {
                    31. + 26. * i as f32
                } else {
                    44.
                };
                let time = label(left, mid, space, text, 14., REG, color);
                tile = tile.child(if compact && !right {
                    time
                } else {
                    time.text_align(TextAlign::Right)
                });
            }
        }
        d = d.child(control(
            tile,
            format!("activity-game-{}", game.app),
            s,
            Action::Game(game.app),
            cx,
        ));
        y += height + extra + 10.;
    }
    (d, y)
}

impl Launcher {
    pub(super) fn community_activity(
        &self,
        mut page: Div,
        w: f32,
        mut y: f32,
        data: &Details,
        allowed: &dyn Fn(u32, &str) -> bool,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let p = &data.public;
        let games = p
            .activity
            .iter()
            .filter(|g| allowed(g.app, &g.title))
            .collect::<Vec<_>>();
        if let Some(owner) = self.profile_id().filter(|_| !games.is_empty()) {
            let summary = games.len() == p.activity.len() && !p.fortnight.is_empty();
            let stacked = summary && w < 506.;
            let height = if stacked { 60. } else { 38. };
            let mut title = rect(0., y, w, height)
                .rounded(px(6.))
                .bg(rgba(CARD))
                .child(glyph(w - 26., height / 2., "right", 17., INK))
                .child(label(
                    10.,
                    19.,
                    225.,
                    "Недавняя активность",
                    20.,
                    FontWeight::LIGHT,
                    WHITE,
                ));
            if summary {
                let left = if stacked { 10. } else { 235. };
                let text = label(
                    left,
                    if stacked { 43. } else { 19. },
                    w - left - 34.,
                    p.fortnight.clone(),
                    if w >= 600. { 20. } else { 15. },
                    FontWeight::LIGHT,
                    WHITE,
                );
                title = title.child(if stacked {
                    text
                } else {
                    text.text_align(TextAlign::Right)
                });
            }
            page = page.child(sidebar::shelf_link(
                title,
                "profile-activity",
                owner,
                Kind::Activity,
                cx,
            ));
            y += height + 8.;
            for game in games {
                let badge = game
                    .badge
                    .and_then(|i| p.badges.get(i))
                    .filter(|b| visible_badge(b, allowed));
                let (card, dy) =
                    game_row(game, badge, w, y, data.panel.unwrap_or(SURFACE), owner, cx);
                page = page.child(card);
                y += dy;
            }
        }
        if let Some((comments, height)) = self.comment_panel(data, w, cx) {
            page = page.child(comments.top(px(y)));
            y += height + 12.;
        }
        (page, y)
    }
}
