//! Game headers share the invitation layout: full art on the right, fading
//! into the logo and the list. A party always occupies a single card.
use super::*;

pub(super) const GAP: f32 = 16.;
const HEADER: f32 = 96.;
const ROW: f32 = 60.;
const MARGIN: f32 = 10.;
const RADIUS: f32 = 16.;
const BASE: u32 = 0x1b1d21;

pub(in crate::view) fn session_mark(width: f32) -> [f32; 5] {
    [RADIUS, 20., 19., (width * 0.53).min(232.), 58.]
}

pub(super) fn columns(width: f32) -> usize {
    (((width + GAP) / (368. + GAP)).floor() as usize).clamp(1, 3)
}

struct SessionLayout {
    width: f32,
    height: f32,
    cols: usize,
}

impl SessionLayout {
    fn new(width: f32, players: usize) -> Self {
        let cols = columns(width).min(players.max(1));
        let height = HEADER + ROW * players.div_ceil(cols) as f32 + MARGIN;
        Self {
            width,
            height,
            cols,
        }
    }

    fn player(&self, n: usize) -> (f32, f32, f32) {
        let pitch = (self.width - MARGIN) / self.cols as f32;
        (
            MARGIN + (n % self.cols) as f32 * pitch,
            HEADER + (n / self.cols) as f32 * ROW,
            pitch - MARGIN,
        )
    }

    // Constrain both dimensions, including narrow portraits and ultrawide
    // custom art. Neither the banner nor the mark uses a centre crop.
    fn artwork(&self, ratio: f32) -> (f32, f32) {
        fit_logo(self.width - 2., self.height.min(216.) - 2., ratio)
    }

    fn background(&self, g: &Game, cx: &mut Cx) -> Div {
        let (w, h) = (self.width, self.height);
        let mut layer = rect(0., 0., w, h).rounded(px(RADIUS)).bg(rgb(BASE));
        let key = g.library_art(Small);
        let dark = art::dark_logo(g.library_art(Logo));
        let mut extent = 1.;
        let mut left = 0.;
        if key != "custom" && !local_art_fallback(g, Small) {
            // Read only the resident asset. picture() observes the same load
            // and repaints us when the dimensions become available.
            let ratio = cx
                .fetch_asset::<art::Art>(&(key, Small))
                .and_then(Result::ok)
                .map(|img| img.size(0))
                .map_or(3.1, |s| s.width.0 as f32 / s.height.0.max(1) as f32);
            let (aw, ah) = self.artwork(ratio);
            left = (w - aw - 1.) / w;
            extent = (ah + 1.) / h;
            layer = layer.child(
                picture(key, Small, aw, ah, RADIUS - 1.)
                    .object_fit(gpui::ObjectFit::Contain)
                    .absolute()
                    .right(px(1.))
                    .top(px(1.)),
            );
        }
        let shade = |angle, color: u32, start, end| {
            rect(0., 0., w, h).rounded(px(RADIUS)).bg(linear_gradient(
                angle,
                linear_color_stop(rgba((color << 8) | 0xff), start),
                linear_color_stop(rgba(color << 8), end),
            ))
        };
        // Tint the quiet part of a wide banner without stretching its artwork.
        let tint = if dark { 0xecd981 } else { g.color };
        layer
            .child(shade(90., BASE, left, left + (1. - left) * 0.68))
            .child(shade(90., tint, 0.06, 0.70).opacity(if dark { 1. } else { 0.18 }))
            .child(shade(
                0.,
                BASE,
                1. - (extent * 0.87).min(134. / h),
                1. - (extent * 0.26).min(34. / h),
            ))
            .child(cover_outline(w, h, RADIUS))
    }
}

impl Launcher {
    pub(super) fn game_sessions(
        &self,
        mut d: Div,
        mut bottom: f32,
        sessions: &BTreeMap<usize, Vec<usize>>,
        w: f32,
        h: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let capacity = columns(w);
        let mut games = sessions
            .iter()
            .filter(|(_, ids)| !ids.is_empty())
            .collect::<Vec<_>>();
        games.sort_by_key(|(_, ids)| std::cmp::Reverse(ids.len()));
        // Assign one track per player up to the available width. Share the
        // spare width in an incomplete row rather than leaving a blank card.
        let mut rest = games.as_slice();
        while !rest.is_empty() {
            let mut tracks = 0;
            let mut take = 0;
            for (_, ids) in rest {
                let need = ids.len().min(capacity);
                if tracks + need > capacity {
                    break;
                }
                tracks += need;
                take += 1;
            }
            let (row, next) = rest.split_at(take);
            rest = next;
            let mut x = 0.;
            let mut height = 0f32;
            for &(&i, ids) in row {
                let span = ids.len().min(capacity);
                let width = ((w + GAP) * span as f32 / tracks as f32) - GAP;
                let layout = SessionLayout::new(width, ids.len());
                height = height.max(layout.height);
                if bottom + layout.height >= self.scroll && bottom <= self.scroll + h + 32. {
                    d = d.child(self.session_card(i, ids, x, bottom, layout, h, cx));
                }
                x += width + GAP;
            }
            bottom += height + GAP;
        }
        (d, bottom)
    }

    fn session_card(
        &self,
        i: usize,
        ids: &[usize],
        x: f32,
        y: f32,
        layout: SessionLayout,
        h: f32,
        cx: &mut Cx,
    ) -> Div {
        let g = &self.games[i];
        let w = layout.width;
        let [_, lx, ly, lw, lh] = session_mark(w);
        let title = format!("{} · В игре: {}", g.title, ids.len());
        let mark_width =
            art::logo_ratio(g.library_art(Logo)).map_or(lw, |ratio| fit_logo(lw, lh, ratio).0);
        let count = row()
            .absolute()
            .left(px(lx + mark_width + 16.))
            .top(px(ly + (lh - 30.) * 0.5))
            .h(px(30.))
            .px(px(11.))
            .gap(px(7.))
            .rounded_full()
            .bg(rgba(0x0b0d12b8))
            .border_1()
            .border_color(rgba(0xffffff29))
            .child(icon("people", 16., WHITE))
            .child(font(ids.len().to_string(), 14., MED, WHITE));
        let heading = rect(0., 0., w, HEADER)
            .rounded_t(px(RADIUS))
            .when(!self.moving_source(i, x, y), |el| {
                el.child(library_logo(g, lx, ly, lw, lh))
            })
            .child(count);
        let mut item = rect(x, y, w, layout.height)
            .rounded(px(RADIUS))
            .child(layout.background(g, cx))
            .child(
                self.friend_link(
                    format!("session{i}"),
                    heading,
                    title,
                    A::Ui(Cmd::Open(
                        i,
                        [x, y - self.scroll, w, layout.height.min(216.)],
                    )),
                    cx,
                )
                .tooltip(|_, cx| cx.new(|_| FriendHint("Открыть страницу игры")).into())
                .hover(|s| s.bg(rgba(0xffffff0b))),
            );
        for (n, &j) in ids.iter().enumerate() {
            let (px0, py, width) = layout.player(n);
            if y + py + 56. < self.scroll || y + py > self.scroll + h + 32. {
                continue;
            }
            let f = &self.rt.contacts[j];
            let status = if f.minutes >= 60 {
                format!("{} в игре", duration(f.minutes))
            } else if f.minutes > 0 {
                format!("{} мин в игре", f.minutes)
            } else if !f.detail.is_empty() {
                f.detail.clone()
            } else {
                f.availability.label().to_owned()
            };
            let player = rect(0., 0., width - 137., 56.)
                .rounded(px(11.))
                .child(rect(9., 7., 42., 42.).child(self.avatar(j, 42., true)))
                .child(label(
                    64.,
                    16.,
                    width - 204.,
                    self.friend_label(j),
                    16.,
                    MED,
                    WHITE,
                ))
                .child(glyph(64., 40., f.store.icon(), 15., SOFT))
                .child(label(85., 40., width - 225., status, 13., REG, SOFT));
            item = item.child(
                rect(px0, py, width, 56.)
                    .rounded(px(11.))
                    .hover(|s| s.bg(rgba(0xffffff14)))
                    .child(self.friend_profile_button(j, player, cx))
                    .child(self.friend_quick_controls(j, width - 133., 10., cx)),
            );
        }
        item
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    #[test]
    fn one_cover_per_game_and_non_overlapping_controls_on_all_rows() {
        for width in [
            368., 390., 430., 505., 660., 792., 920., 1029., 1030., 1470., 1902., 3280.,
        ] {
            for players in [1, 2, 3, 4, 5, 6, 7, 9, 65, 257] {
                let layout = SessionLayout::new(width, players);
                for ratio in [0.6, 1., 1.77, 2.14, 3.1, 7.] {
                    let (aw, ah) = layout.artwork(ratio);
                    assert!(aw <= width - 2. && ah <= layout.height - 2.);
                    assert!((aw / ah - ratio).abs() < 0.001);
                }
                let mut last = (0., 0., 0.);
                for idx in 0..players {
                    let (x, y, w) = layout.player(idx);
                    assert!(w >= 300. && x >= 10. && x + w <= width - 9.);
                    assert!(y + 55. <= layout.height - 9.);
                    assert!(y >= HEADER);
                    if idx > 0 {
                        assert!(y >= last.1 + 60. || (y == last.1 && x >= last.0 + last.2 + 9.));
                    }
                    last = (x, y, w);
                }
                assert!(layout.height - last.1 - 55. < 80.);
            }
        }
    }

    #[gpui::test]
    fn party_header_is_a_keyboard_target_and_uses_the_same_origin_on_return(
        cx: &mut TestAppContext,
    ) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            window.focus(&a.focus, cx);
            a.rt = runtime::Runtime::preview();
            a.rt.prefs.top_nav = true;
            a.rt.contacts.truncate(1);
            a.rt.contacts[0].availability = Availability::Online;
            a.rt.contacts[0].game = a.games[0].key.to_string();
            a.rt.contacts[0].app = a.games[0].steam;
            a.goto(P::Friends);
            a.motion = true;
            a.studio.freeze = Some(0.13);
            a
        });
        ui.simulate_resize(gpui::size(px(1120.), px(790.)));
        ui.run_until_parked();
        // simulate_keystrokes only sends key down. GPUI activates on release.
        for key in ["tab", "tab", "shift-tab", "enter"] {
            ui.simulate_keystrokes(key);
            ui.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
            });
            ui.run_until_parked();
        }
        ui.run_until_parked();
        app.update(ui, |a, _| {
            assert!(a.page == P::Game(0));
            let flight = a.studio.flight.expect("opening from a party header");
            assert!(flight.old == P::Friends && !flight.closing);
            assert_eq!(flight.from[0], 0.);
            assert_eq!(flight.from[2], 1120. - a.studio.pad * 2.);
            assert_eq!(flight.from[3], SessionLayout::new(flight.from[2], 1).height);
            a.go_back();
            let back = a.studio.flight.unwrap();
            assert!(back.closing && back.from == flight.from);
        });
    }

    #[gpui::test]
    fn large_game_session_filters_and_scrolls_without_repeating_the_title(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = runtime::Runtime::preview();
            a.goto(P::Friends);
            let mut person = a.rt.contacts[0].clone();
            person.availability = Availability::Online;
            person.game = a.games[0].key.to_string();
            person.app = a.games[0].steam;
            a.rt.contacts = vec![person; 19];
            for (i, p) in a.rt.contacts.iter_mut().enumerate() {
                p.name = format!("Игрок {i}");
                p.id = 76561198000000001 + i as u64;
                p.store = if i % 2 == 0 {
                    Store::Steam
                } else {
                    Store::Epic
                };
            }
            a.preview_friend_stars(&[1, 2]);
            a.preview_friends_playing();
            for w in [812., 920., 1800., 1902.] {
                let groups = a.friend_groups();
                assert_eq!(
                    (groups.playing, groups.sessions.len(), groups.starred.len()),
                    (19, 1, 2)
                );
                assert_eq!(groups.sessions[&0].len(), 17);
                assert!(groups.sessions[&0]
                    .iter()
                    .all(|i| !groups.starred.contains(i)));
                let expected = SessionLayout::new(w, 17).height + GAP;
                for scroll in [0., 300., 610., 5000.] {
                    a.scroll = scroll;
                    assert_eq!(
                        a.game_sessions(div(), 0., &groups.sessions, w, 560., cx).1,
                        expected
                    );
                }
            }
            a.act(A::FilterFriends(Some(Store::Epic)), cx);
            assert_eq!(
                a.friend_groups().sessions[&0],
                vec![3, 5, 7, 9, 11, 13, 15, 17]
            );
            a.preview_friend_search("Игрок 17");
            assert_eq!(a.friend_groups().sessions[&0], vec![17]);
            a.act(A::FilterFriends(Some(Store::Steam)), cx);
            assert_eq!(a.friend_groups().total, 0);
        });
    }
}
