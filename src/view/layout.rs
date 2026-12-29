use super::*;

// Keep absolute row indices: the scrollbar, click origins and return flights
// all use the complete list even when only a short window is materialized.
fn browser_rows(
    studio: &mut Studio,
    games: &[Game],
    groups: Vec<Vec<usize>>,
    h: f32,
) -> (f32, Vec<(usize, usize, Option<usize>, usize)>) {
    let mut total = 0;
    for (n, items) in groups.iter().enumerate() {
        if !items.is_empty() {
            total += 1;
            if !studio.browser_folded.contains(&n) {
                total += items.len();
            }
        }
    }
    let full = total as f32 * 36. + 14.;
    let limit = (full - h).max(0.);
    studio.browser_target = studio.browser_target.clamp(0., limit);
    studio.browser_scroll = studio.browser_scroll.clamp(0., limit);
    let first = ((studio.browser_scroll / 36.) as usize).saturating_sub(2);
    let end = ((studio.browser_scroll + h) / 36.) as usize + 1;
    studio
        .browser_order
        .resize_with(groups.len(), BrowserOrder::default);
    let mut rows = Vec::new();
    let mut next = 0;
    for (n, items) in groups.into_iter().enumerate() {
        if next >= end {
            break;
        }
        if items.is_empty() {
            continue;
        }
        if next >= first {
            rows.push((next, n, None, items.len()));
        }
        next += 1;
        if studio.browser_folded.contains(&n) {
            continue;
        }
        let start = next;
        next += items.len();
        if next <= first || start >= end {
            continue;
        }
        let sorted = studio.browser_order[n].alphabetical(items, games);
        for k in first.max(start)..end.min(next) {
            rows.push((k, n, Some(sorted[k - start]), 0));
        }
    }
    (full, rows)
}

impl Launcher {
    pub fn top_navigation(&self, w: f32, cx: &mut Cx) -> Div {
        use library::downloads::{percent, Phase};
        const TRANSFER_WIDTH: f32 = 106.;
        let transfer = self.navigation_transfer();
        let update = self.rt.updater.badge();
        // Reserve both shortcuts and their gaps before sizing the account and navigation.
        let room =
            w - if transfer.is_some() {
                TRANSFER_WIDTH + 3.
            } else {
                0.
            } - if update.is_some() { 35. } else { 0. };
        let compact = room < 1170.;
        let tight = room < 910.;
        let padding = if tight {
            5.
        } else if compact {
            9.
        } else {
            16.
        };
        let mut d = rect(0., 0., w, TOP_NAV)
            .occlude()
            // D3D11 blends the blurred scene into this fill. Lowering its
            // alpha would also expose the sharp image behind the menu.
            .bg(hsla(0.71875, 0., 0.084, 0.997))
            // GPUI splits bordered fills into strips. Put the border on the
            // tint so the renderer captures the backdrop only once.
            .child(
                rect(0., 0., w, TOP_NAV)
                    .bg(rgba(0x17171766))
                    .border_b_1()
                    .border_color(rgba(0xffffff12)),
            )
            .flex()
            .items_center()
            .gap(px(3.));
        // Keep the 116 × 30 wordmark until the other controls need the space.
        d = d.child(
            div()
                .relative()
                .flex_initial()
                .w(px(146.))
                .min_w(px(90.))
                .px(px(15.))
                .h_full()
                .flex()
                .items_center()
                .window_control_area(WindowControlArea::Drag)
                .child(
                    svg()
                        .debug_selector(|| "upper-dash".into())
                        .path("dash-srez.svg")
                        .w_full()
                        .h(px(30.))
                        .text_color(rgb(WHITE)),
                ),
        );
        for (n, (page, name)) in NAVIGATION.iter().copied().enumerate() {
            let t = motion::smooth(self.studio.nav[n]);
            let size = if compact { 16. } else { 18. };
            let unread = if page == P::Friends {
                self.rt.messenger.total_unread()
            } else {
                0
            };
            // The 99+ pill extends past the icon slot. Reserve its clearance
            // even with zero unread so an incoming message never moves a tab.
            let gap = if compact { 5. } else { 8. };
            let gap = if page == P::Friends {
                gap + size * 0.25
            } else {
                gap
            };
            let item = div()
                .relative()
                .flex_none()
                .h(px(38.))
                .px(px(padding))
                .rounded(px(11.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(gap))
                .bg(rgba(0xffffff00 | (t * 38.) as u32))
                .child(if unread > 0 {
                    social::nav_unread(unread, size)
                } else {
                    self.nav_symbol(n, size)
                })
                .child(
                    font(name, if compact { 13. } else { 14.5 }, MED, WHITE)
                        .opacity(0.82 + t * 0.18),
                );
            d = d.child(
                click(format!("upper-{n}"), item, A::Go(page), cx).hover(|s| s.bg(rgb(HOVER))),
            );
        }
        let photo = rect(6., 5., 28., 28.)
            .rounded(px(7.))
            .bg(rgb(HOVER))
            .flex()
            .items_center()
            .justify_center();
        let photo = if let Some(path) = &self.rt.avatar {
            photo.child(art::framed(img(path.clone()), 28., 28., 7.))
        } else if self.demo {
            photo.child(img("cat.svg").size(px(28.)).rounded(px(7.)))
        } else {
            photo.child(font(
                self.name().chars().take(1).collect::<String>(),
                14.,
                MED,
                WHITE,
            ))
        };

        d.child(
            div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag),
        )
        .when_some(update, |bar, status| {
            let item = div()
                .flex_none()
                .flex()
                .items_center()
                .h(px(36.))
                .px(px(8.))
                .gap(px(6.))
                .rounded(px(9.))
                .bg(rgba(0x74bcff20))
                .child(icon("refresh", 16., 0x74bcff))
                .when(room >= 1300., |item| {
                    item.child(font(status, 13., MED, WHITE))
                });
            bar.child(
                click("upper-update", item, A::Go(P::Downloads), cx).hover(|s| s.bg(rgb(HOVER))),
            )
        })
        .when_some(transfer, |bar, t| {
            let (phase, progress) = self.navigation_status(t);
            let symbol = match t.phase {
                Phase::Paused => "pause",
                Phase::Waiting | Phase::Queued => "clock",
                Phase::Staging | Phase::Verifying => "disk",
                _ => "download",
            };
            let status = progress.map_or_else(|| phase.to_owned(), percent);
            let item = div()
                .flex_none()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(9.))
                .w(px(TRANSFER_WIDTH))
                .h(px(36.))
                .px(px(6.))
                .gap(px(5.))
                .child(icon(symbol, 16., 0x74bcff))
                .child(if t.applying_changes() && progress.is_none() {
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(font("Применение", 11., MED, WHITE))
                        .child(font("изменений", 11., MED, WHITE))
                } else {
                    font(status, 12., MED, WHITE).truncate()
                })
                .when_some(progress, |item, p| {
                    item.pb(px(5.))
                        .child(navigation_meter(9., 29., TRANSFER_WIDTH - 18., p))
                });
            bar.child(
                click("upper-download", item, A::Go(P::Downloads), cx).hover(|s| s.bg(rgb(HOVER))),
            )
        })
        .child(
            click(
                "upper-profile",
                div()
                    .relative()
                    .flex_none()
                    .h(px(38.))
                    .pl(px(42.))
                    .pr(px(10.))
                    .rounded(px(10.))
                    .bg(rgba(0xffffff12))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(photo)
                    .when(!tight, |account| {
                        account.child(
                            font(self.name(), 14., MED, WHITE)
                                .max_w(px(if compact { 67. } else { 152. }))
                                .truncate(),
                        )
                    })
                    .child(icon("down", 13., MUTED)),
                A::Show(D::Account),
                cx,
            )
            .hover(|s| s.bg(rgb(HOVER))),
        )
        .child(div().flex_none().w(px(WINDOW_CONTROLS + 10.)))
    }
    pub(super) fn nav_symbol(&self, n: usize, size: f32) -> Div {
        let t = motion::smooth(self.studio.nav[n]);
        div()
            .relative()
            .flex_none()
            .size(px(size))
            .child(
                glyph(
                    0.,
                    size / 2.,
                    ["home", "library", "bag", "people", "person"][n],
                    size,
                    MUTED,
                )
                .opacity(1. - t),
            )
            .child(
                glyph(
                    0.,
                    size / 2.,
                    [
                        "filled",
                        "books-solid",
                        "bag-solid",
                        "people-solid",
                        "person-solid",
                    ][n],
                    size,
                    WHITE,
                )
                .opacity(t),
            )
    }
    pub(super) fn library_browser(
        &mut self,
        side: f32,
        h: f32,
        library: shelves::LibraryRows,
        cx: &mut Cx,
    ) -> Div {
        let mut list = rect(0., TOP_NAV, side, h)
            .bg(rgb(SIDE))
            .overflow_hidden()
            .border_r_1()
            .border_color(rgba(0xffffff12));
        let (full, rows) = browser_rows(&mut self.studio, &self.games, library.groups, h);
        let limit = (full - h).max(0.);
        let pos = self.studio.browser_scroll;
        for (k, n, index, count) in rows {
            let y = 7. + 36. * k as f32 - pos;
            if y < -36. || y > h {
                continue;
            }
            let Some(i) = index else {
                let closed = self.studio.browser_folded.contains(&n);
                list = list.child(
                    rect(6., y, side - 16., 34.)
                        .id(("browser-group", n))
                        .cursor_pointer()
                        .rounded(px(7.))
                        .hover(|s| s.bg(rgb(HOVER)))
                        .child(glyph(
                            6.,
                            17.,
                            if closed { "right" } else { "down" },
                            13.,
                            MUTED,
                        ))
                        .child(label(
                            24.,
                            17.,
                            side - 76.,
                            self.studio.shelves[n].name.clone(),
                            13.,
                            BOLD,
                            SOFT,
                        ))
                        .child(
                            label(side - 52., 17., 30., count.to_string(), 12., MED, MUTED)
                                .text_align(TextAlign::Right),
                        )
                        .on_click(cx.listener(move |a, _, _, cx| {
                            if !a.studio.browser_folded.insert(n) {
                                a.studio.browser_folded.remove(&n);
                            }
                            cx.notify();
                        })),
                );
                continue;
            };
            let g = &self.games[i];
            let row = self.display_transfer(g);
            let mut icon = art::Kind::AppIcon(g.steam);
            // Local shortcuts without publisher art can still have a cover
            // or banner selected in DASH. Keep explicit icons first.
            if g.steam == 0 && g.library_art(icon) == "custom" {
                if let Some(kind) = [art::Kind::Cover, art::Kind::Small]
                    .into_iter()
                    .find(|&kind| g.custom_art(kind))
                {
                    icon = kind;
                }
            }
            let icon_key = g.library_art(icon);
            let mid = if row.is_some() { 10. } else { 18. };
            let origin = [12. - side - self.studio.pad, y + 8., 20., 20.];
            // A game can appear in several groups. Remember the clicked
            // group, then follow that row if the list scrolls or reorders.
            let pickup = self.studio.flight.filter(|f| {
                f.old == P::Games
                    && f.game == i
                    && f.from[0] < 0.
                    && f.from[2] == 20.
                    && self
                        .studio
                        .picked_shelf
                        .get()
                        .map_or_else(|| (f.from[1] - origin[1]).abs() < 0.5, |picked| picked == n)
            });
            if let Some(f) = pickup {
                self.studio.picked_shelf.set(Some(n));
                self.studio
                    .landing
                    .set(Some([origin[0], origin[1] + f.offset, 20., 20.]));
            }
            let mut entry = rect(0., y, side - 7., 36.)
                .rounded(px(7.))
                .child(
                    rect(12., 8., 20., 20.)
                        .opacity(if pickup.is_some() { 0. } else { 1. })
                        .rounded(px(4.))
                        .bg(rgb(HOVER))
                        .overflow_hidden()
                        .when(!g.custom_art(icon), |d| {
                            d.child(
                                label(
                                    0.,
                                    10.,
                                    20.,
                                    g.title.chars().take(1).collect::<String>(),
                                    12.,
                                    MED,
                                    SOFT,
                                )
                                .text_align(TextAlign::Center),
                            )
                        })
                        .when(icon_key != "custom" || g.steam > 0, |d| {
                            d.child(
                                picture(icon_key, icon, 20., 20., 4.)
                                    .absolute()
                                    .left_0()
                                    .top_0(),
                            )
                        }),
                )
                .child(label(
                    40.,
                    mid,
                    side - 53.,
                    g.title.clone(),
                    14.,
                    MED,
                    if row.is_some() {
                        0x79c6ff
                    } else if g.installed() {
                        WHITE
                    } else {
                        MUTED
                    },
                ));
            if let Some(row) = row {
                let (phase, progress) = self.navigation_status(row);
                let status = match progress {
                    Some(p) if row.applying_changes() => {
                        format!("Применение · {}", library::downloads::percent(p))
                    }
                    Some(p) => format!("{phase} · {}", library::downloads::percent(p)),
                    None => phase.to_owned(),
                };
                let status = if g.sources.len() > 1 && !row.applying_changes() {
                    format!("{} · {}", row.target.store().label(), status)
                } else {
                    status
                };
                entry = entry.child(label(40., 26., side - 53., status, 11., MED, 0x79c6ff));
            }
            list = list.child(
                click(
                    format!("browse-{n}-{i}"),
                    entry,
                    A::Ui(Cmd::Open(i, origin)),
                    cx,
                )
                .hover(|s| s.bg(rgb(HOVER))),
            );
        }
        if limit > 0. {
            let thumb = ((h - 16.) * h / full).max(32.);
            let travel = h - 16. - thumb;
            list = list.child(
                rect(side - 11., 8. + pos / limit * travel, 11., thumb)
                    .id("library-thumb")
                    .rounded_full()
                    .child(rect(3., 0., 4., thumb).rounded_full().bg(rgba(0xffffff58)))
                    .hover(|s| s.bg(rgba(0xffffff15)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |a, e: &MouseDownEvent, _, cx| {
                            a.studio.browser_grab =
                                Some((e.position.y.into(), pos, limit / travel));
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        div().child(list.id("game-browser").on_scroll(cx.listener(
            move |a, e: &ScrollEvent, _, cx| {
                a.studio.browser_target = (a.studio.browser_target
                    - f32::from(e.delta.pixel_delta(px(36.)).y))
                .clamp(0., limit);
                cx.stop_propagation();
                cx.notify();
            },
        )))
    }
    pub(super) fn account_menu(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let rows = [
            ("Мой профиль", "person", A::Go(P::Showcase)),
            ("Кто играет?", "shuffle", A::Show(D::Players)),
            ("Баланс", "bag", A::Show(D::Balances)),
            (
                "Инвентарь Steam",
                "grid",
                A::Ui(Cmd::Inventory(crate::inventory::Action::Open)),
            ),
            ("Друзья", "people", A::Go(P::Friends)),
            ("Загрузки", "download", A::Go(P::Downloads)),
            ("Big Picture", "expand", A::Ui(Cmd::Couch)),
            ("Настройки", "gear", A::Show(D::Settings)),
        ];
        let rows = rows.into_iter().filter(|(_, _, action)| {
            !matches!(action, A::Ui(Cmd::Inventory(_))) || self.region.includes(Store::Steam)
        });
        let height = 12. + rows.clone().count() as f32 * 38.;
        let (x, y) = if self.rt.prefs.top_nav {
            (w - WINDOW_CONTROLS - 224., TOP_NAV + 4.)
        } else {
            (12., h - height - 84.)
        };
        let mut menu = panel(x, y, 214., height, 14.)
            .occlude()
            .bg(rgb(0x252525))
            .border_color(rgba(0xffffff16))
            .shadow_lg();
        for (n, (title, symbol, action)) in rows.enumerate() {
            menu = menu.child(
                click(
                    format!("account-{n}"),
                    rect(6., 6. + n as f32 * 38., 202., 38.)
                        .rounded(px(9.))
                        .child(glyph(12., 19., symbol, 17., SOFT))
                        .child(label(41., 19., 155., title, 14., MED, WHITE)),
                    action,
                    cx,
                )
                .hover(|s| s.bg(rgb(HOVER))),
            );
        }
        rect(0., 0., w, h)
            .child(
                click(
                    "dismiss-account",
                    rect(0., 0., w, h).occlude(),
                    A::Dismiss,
                    cx,
                )
                .cursor_default(),
            )
            .child(menu)
    }
}

#[cfg(test)]
mod browser_tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn browser_keeps_absolute_indices_and_clamps_after_folding() {
        let mut studio = Studio::default();
        let mut games = vec![crate::fixtures::library().remove(0); 2000];
        for (i, game) in games.iter_mut().enumerate() {
            game.title = format!("{i:04}");
        }
        let groups = || vec![vec![], vec![1], (0..2000).rev().collect()];
        studio.browser_folded.insert(1);
        for offset in [0., 43., 8234.25, 50_000., 100_000.] {
            studio.browser_scroll = offset;
            studio.browser_target = offset;
            let (full, rows) = browser_rows(&mut studio, &games, groups(), 252.);
            assert_eq!(full, 2002. * 36. + 14.);
            assert!(rows.len() <= 10);
            let visible = |k: usize| {
                let y = 7. + 36. * k as f32 - studio.browser_scroll;
                (-36.0..=252.0).contains(&y)
            };
            let actual: Vec<_> = rows.into_iter().filter(|r| visible(r.0)).collect();
            let expected: Vec<_> = (0..2002)
                .filter(|&k| visible(k))
                .map(|k| match k {
                    0 => (0, 1, None, 1),
                    1 => (1, 2, None, 2000),
                    _ => (k, 2, Some(k - 2), 0),
                })
                .collect();
            assert_eq!(actual, expected);
        }
        studio.browser_folded.insert(2);
        let (full, rows) = browser_rows(&mut studio, &games, groups(), 252.);
        assert_eq!(full, 86.);
        assert_eq!((studio.browser_scroll, studio.browser_target), (0., 0.));
        assert_eq!(rows, vec![(0, 1, None, 1), (1, 2, None, 2000)]);
    }

    #[test]
    fn browser_order_tracks_title_edits_and_reordered_equal_titles() {
        let mut order = BrowserOrder::default();
        let mut games = crate::fixtures::library();
        games[0].title = "Я".into();
        games[1].title = "А".into();
        assert_eq!(order.alphabetical(vec![0, 1], &games), &[1, 0]);
        games[0].title = "а".into();
        assert_eq!(order.alphabetical(vec![0, 1], &games), &[0, 1]);
        assert_eq!(order.alphabetical(vec![1, 0], &games), &[1, 0]);
        assert_eq!(order.alphabetical(vec![0], &games), &[0]);
    }
}
