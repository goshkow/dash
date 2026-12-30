use super::*;
use std::sync::{Arc, LazyLock};

fn smooth_opacity(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

// Keep a fully opaque band before the clipped edge. A parent opacity applies
// separately to each descendant in GPUI, so the mask stays outside the scene.
pub(super) fn bottom_fade(w: f32, h: f32, top: f32) -> gpui::Img {
    static MASK: LazyLock<Arc<RenderImage>> = LazyLock::new(|| {
        let [_, r, g, b] = NIGHT.to_be_bytes();
        let mask = image::RgbaImage::from_fn(4, 256, |_, y| {
            let alpha = smooth_opacity(y as f32 / 236.);
            image::Rgba([r, g, b, (255. * alpha).round() as u8])
        });
        art::render_bitmap(mask.into())
    });
    img(Arc::clone(&MASK))
        .absolute()
        .left_0()
        .top(px(top))
        .w(px(w))
        .h(px(h))
        .object_fit(ObjectFit::Fill)
}

// Dark logos need the banner’s original colours. Shade the controls instead,
// anchored to their actual baseline rather than to the screen aspect ratio.
fn hero_baselines(l: Layout, home: bool) -> (f32, f32) {
    let y = if home {
        l.h - 153. * l.scale
    } else {
        l.top - 62. * l.scale
    };
    (y, y - if home { 72. * l.scale } else { 58. * l.scale })
}

fn controls_fade(l: Layout, home: bool) -> gpui::Img {
    static MASK: LazyLock<Arc<RenderImage>> = LazyLock::new(|| {
        let mask = image::RgbaImage::from_fn(160, 192, |x, y| {
            let side = 1. - smooth_opacity((x as f32 / 159. - 0.39) / 0.53);
            let alpha =
                smooth_opacity(y as f32 / 47.) * side * smooth_opacity((191. - y as f32) / 78.);
            image::Rgba([6, 9, 15, (186. * alpha).round() as u8])
        });
        art::render_bitmap(mask.into())
    });
    let (_, meta) = hero_baselines(l, home);
    let span = if home { 126. } else { 86. } * l.scale;
    img(Arc::clone(&MASK))
        .absolute()
        .left_0()
        .top(px(meta - span))
        .w(px(l.w))
        .h(px(span * 4.))
        .object_fit(ObjectFit::Fill)
}

fn top_fade(w: f32, h: f32) -> gpui::Img {
    static MASK: LazyLock<Arc<RenderImage>> = LazyLock::new(|| {
        let mask = image::RgbaImage::from_fn(4, 256, |_, y| {
            let alpha = smooth_opacity(1. - y as f32 / 255.);
            image::Rgba([8, 11, 18, (228. * alpha).round() as u8])
        });
        art::render_bitmap(mask.into())
    });
    img(Arc::clone(&MASK))
        .absolute()
        .left_0()
        .top_0()
        .w(px(w))
        .h(px(h))
        .object_fit(ObjectFit::Fill)
}

fn tab_icon(tab: Tab) -> &'static str {
    match tab {
        Tab::Home => "home",
        Tab::Library => "library",
        Tab::Store => "bag",
        Tab::Friends => "people",
        Tab::Downloads => "download",
    }
}

// The rail's fractional column is continuous even when another input arrives
// mid-slide. Keep both shortcuts visible when the first game is selected.
fn home_slot(l: Layout, cursor: f32, index: usize) -> [f32; 3] {
    let delta = index as f32 - cursor;
    let extra = l.home_growth();
    let grow = extra * (1. - delta.abs()).max(0.);
    let x = l.pad + (delta + cursor.min(2.)) * (l.card[0] + l.gap) + extra * delta.clamp(0., 1.);
    [x, l.card[0] + grow, l.card[1] + grow * 1.5]
}

fn home_frame(l: Layout, cursor: f32) -> [f32; 3] {
    let start = cursor.floor() as usize;
    let from = home_slot(l, cursor, start);
    let to = home_slot(l, cursor, start + 1);
    let t = cursor.fract();
    // Ease between the two painted edges while the posters trade size.
    // The cursor already carries the controller's interrupted scroll curve.
    let mix = if start < 2 {
        smooth_opacity(t)
    } else {
        2. * t - smooth_opacity(t)
    };
    std::array::from_fn(|i| from[i] + mix * (to[i] - from[i]))
}

fn home_ring(l: Layout, cursor: f32, inset: f32) -> Div {
    static HALO: LazyLock<Arc<RenderImage>> = LazyLock::new(|| {
        let mask = image::RgbaImage::from_fn(192, 256, |x, y| {
            let dx = ((x as f32 - 95.5).abs() - 51.).max(0.);
            let dy = ((y as f32 - 127.5).abs() - 83.).max(0.);
            let d = dx.hypot(dy) - 13.;
            let alpha = if d < 0. {
                0.
            } else {
                (1. - d / 29.).max(0.).powi(3)
            };
            image::Rgba([181, 213, 244, (alpha * 116.) as u8])
        });
        art::render_bitmap(mask.into())
    });
    let [x, w, h] = home_frame(l, cursor);
    let edge = (3.5 * l.scale).max(2.);
    let bleed = edge + 1.5 * l.scale;
    let light = w * 0.25;
    rect(x, inset, w, h)
        .child(
            img(Arc::clone(&HALO))
                .absolute()
                .left(px(-light))
                .top(px(-light))
                .w(px(w + 2. * light))
                .h(px(h + 2. * light))
                .object_fit(ObjectFit::Fill),
        )
        .child(
            rect(-bleed, -bleed, w + 2. * bleed, h + 2. * bleed)
                .rounded(px(12. * l.scale + bleed))
                .border(px(edge))
                .border_color(rgb(0xf1f7ff)),
        )
}

fn home_poster(game: &Game, w: f32, h: f32, r: f32) -> Div {
    if local_art_fallback(game, Cover) {
        return library_poster(game, w, h, r);
    }
    let title = game.title.clone();
    let color = game.color;
    let glyph = personal_icon(game);
    let cover = game.library_art(Cover);
    let fallback = move || {
        rect(0., 0., w, h)
            .rounded(px(r))
            .overflow_hidden()
            .bg(linear_gradient(
                145.,
                linear_color_stop(rgb(color), 0.),
                linear_color_stop(rgb(0x171b23), 1.),
            ))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(w * 0.10))
            .child(game_glyph(glyph, w * 0.31, SILVER))
            .child(
                font(title.clone(), w * 0.125, MED, WHITE)
                    .w(px(w * 0.86))
                    .whitespace_normal()
                    .line_clamp(3)
                    .max_h(px(h * 0.45))
                    .overflow_hidden()
                    .text_align(TextAlign::Center),
            )
            .into_any_element()
    };
    let card = rect(0., 0., w, h);
    let card = if cover == "custom" {
        card.child(fallback())
    } else {
        card.child(
            picture(cover, Cover, w, h, r)
                .with_loading(fallback.clone())
                .with_fallback(fallback),
        )
    };
    card.child(cover_outline(w, h, r))
}

#[cfg(test)]
mod tests {
    use super::{home_frame, home_slot, Layout, Tab};

    #[::core::prelude::v1::test]
    fn home_frame_follows_the_painted_rail_across_reversals_and_skipped_games() {
        for (w, h) in [(960., 540.), (1920., 1080.), (3440., 1440.)] {
            let l = Layout::new(w, h, Tab::Home);
            assert_eq!(home_slot(l, 2., 0)[0], l.pad);
            for index in 0..15 {
                let at = index as f32;
                let rest = home_frame(l, at);
                assert_eq!(rest, home_slot(l, at, index));
                assert!((rest[2] - 1.5 * rest[1]).abs() < 0.001);
                let midway = home_frame(l, at + 0.5);
                assert!(midway[1] > l.card[0] && midway[1] < rest[1]);
                for t in [at + 0.2, at + 0.67, at + 0.34, at + 0.99] {
                    let [x, width, _] = home_slot(l, t, index);
                    let next = home_slot(l, t, index + 1);
                    assert!((next[0] - x - width - l.gap).abs() < 0.001);
                    let [edge, width, height] = home_frame(l, t);
                    assert!(edge >= x && edge <= next[0]);
                    assert!((height - width * 1.5).abs() < 0.001);
                }
                if index > 0 {
                    for side in [at - 0.0001, at + 0.0001] {
                        let near = home_frame(l, side);
                        assert!((near[0] - rest[0]).abs() < 0.1);
                        assert!((near[1] - rest[1]).abs() < 0.1);
                    }
                }
            }
        }
    }
}

impl Launcher {
    pub(super) fn couch_shelf(&self, l: Layout, cx: &mut Cx) -> Div {
        if self.rt.couch.hub_preview() {
            return self.couch_hub(l, cx);
        }
        let mut scene = self.couch_shelf_background(l);
        if self.rt.couch.tab == Tab::Home && self.rt.couch.hub.opacity > 0. {
            scene = scene.child(self.hub_backdrop_layer(l, 0.));
        }
        scene.child(self.couch_shelf_content(l, cx))
    }

    fn shelf_storefront_visible(&self) -> bool {
        let state = &self.rt.couch;
        state.store_preview()
            || state.shelf().is_some()
            || (state.tab == Tab::Store
                && state.from_shortcut
                && state.rows.is_empty()
                && state.filter() == 0
                && !state.filtered())
    }

    // Both sides of the Home/detail transition use this same full-size Hero.
    // Crop only once using the actual source ratio, including 16:9 artwork.
    pub(super) fn couch_shelf_background(&self, l: Layout) -> Div {
        let Layout { w, h, .. } = l;
        let state = &self.rt.couch;
        let home = state.tab == Tab::Home;
        let storefront = self.shelf_storefront_visible();
        // A scrolled library hides the grid header. Its personal page still
        // brings back a full-height banner while the grid slides away.
        let personal = state
            .card
            .as_ref()
            .filter(|c| c.home)
            .map_or(0., |c| c.reveal.clamp(0., 1.));
        let collapse = if storefront {
            0.
        } else {
            state.header_collapse * (1. - personal)
        };
        let view = rect(0., 0., w, h).overflow_hidden().bg(rgb(NIGHT));
        if collapse >= 1. {
            return view;
        }
        let open = state
            .store_slide
            .as_ref()
            .map_or(if home { 0. } else { 1. }, |t| t.open);
        // Derive shading from the painted rail position. Reversing on the
        // second shortcut must not restart either gradient at full strength.
        let cursor = state
            .store_slide
            .as_ref()
            .map_or(state.scroll_row, |slide| slide.offset * (1. - slide.open));
        let store_mix = if home || state.store_slide.is_some() {
            1. - smooth_opacity(cursor)
        } else if storefront {
            1.
        } else {
            0.
        };
        let hub_mix = if home {
            smooth_opacity(1. - (cursor - 1.).abs())
        } else {
            0.
        };
        let full = if storefront || home && state.previous_tab == Tab::Home {
            1.
        } else if home {
            smooth_opacity(state.tab_progress)
        } else if state.previous_tab == Tab::Home {
            1. - smooth_opacity(state.tab_progress)
        } else {
            0.
        };
        let full = full.max(personal);
        let art_h = h * (0.72 + full * 0.28);
        let depth = art_h * (0.62 - full * (0.26 - 0.26 * store_mix - 0.12 * hub_mix));
        let away = if storefront { open } else { 1. - full };
        let shade = 0.68 * store_mix + 0.32 * hub_mix + 0.19 * away;
        let mut scene = rect(0., 0., w, art_h).overflow_hidden().bg(linear_gradient(
            126.,
            linear_color_stop(rgb(NIGHT), 0.08),
            linear_color_stop(rgb(0x293d54), 1.),
        ));
        let banner = |key| picture(key, Hero, w, h, 0.).absolute().left_0().top_0();
        let previous = state.previous_art.and_then(|a| a.hero);
        if let Some(key) = state.art.and_then(|a| a.hero) {
            let alpha = if previous.is_some() {
                1.
            } else {
                state.art_progress
            };
            scene = scene.child(banner(key).opacity(alpha));
        }
        if let Some(key) = previous {
            scene = scene.child(banner(key).opacity(1. - state.art_progress));
        }
        // For dark wordmarks let the actual banner show through. Change the
        // full scene's contrast along with its crossfade, never paint a halo.
        let ink = |a: Backdrop| {
            if a.logo.is_some_and(art::dark_logo) { 1. } else { 0. }
        };
        let dark = state.previous_art.map_or(0., ink) * (1. - state.art_progress)
            + state.art.map_or(0., ink) * state.art_progress;
        let reveal = if matches!(state.tab, Tab::Downloads | Tab::Library) || home && !storefront {
            dark
        } else {
            0.
        };
        let header = 0.46 + 0.09 * away;
        view.child(
            scene
                .child(fade(w, h, 90., 0x080b12ee, 0x080b1200, 0.74).opacity(1. - reveal * 0.74))
                .when(reveal > 0. && state.art.is_some_and(|a| a.hero.is_none()), |v| {
                    v.child(fade(w, h, 90., 0xffffffbf, 0xffffff00, 0.9).opacity(reveal))
                })
                .child(top_fade(w, art_h * (header + (0.39 - header) * reveal)))
                .when(reveal > 0., |v| {
                    v.child(controls_fade(l, home).opacity(reveal))
                })
                .child(
                    rect(0., 0., w, art_h)
                        .bg(rgb(NIGHT))
                        .opacity(shade + (1. - shade) * collapse),
                ),
        )
        .child(bottom_fade(w, depth + 2., art_h - depth))
    }

    pub(super) fn couch_shelf_content(&self, l: Layout, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let Layout { w, h, scale: s, .. } = l;
        let home = state.tab == Tab::Home;
        let storefront = self.shelf_storefront_visible();
        let open = state
            .store_slide
            .as_ref()
            .map_or(if home { 0. } else { 1. }, |t| t.open);
        let home_layout = Layout::new(w, h, Tab::Home);
        let travel = if state.deep_store_return() {
            h
        } else {
            storefront::StoreLayout::travel(home_layout)
        };
        let collapse = if storefront {
            0.
        } else {
            state.header_collapse
        };
        let remaining = 1. - state.tab_progress;
        let (slide, lift) = if state.from_shortcut {
            (0., remaining * h * 0.17)
        } else if matches!(state.focused(), Some(Entry::Shortcut(tab)) if *tab == state.previous_tab)
        {
            (0., -remaining * h * 0.14)
        } else {
            (remaining * state.tab_direction * s * 50., 0.)
        };
        let mut view = rect(0., 0., w, h).overflow_hidden();
        if storefront {
            let moving = state.store_slide.is_some();
            let opacity = if moving || !home {
                1.
            } else {
                smooth_opacity(state.progress)
            };
            view = view.child(
                self.couch_storefront(home_layout, open, cx)
                    .opacity(opacity),
            );
            if open < 1. {
                view = view.child(
                    rect(0., -travel * open, w, h)
                        .opacity(1. - smooth_opacity(open))
                        .child(self.couch_header(home_layout, cx))
                        .child(self.couch_cards(home_layout, cx)),
                );
            }
            view = view.child(self.couch_footer(l, cx));
            if moving {
                // The rail still on screen belongs to the previous input context.
                view = view.child(rect(0., 0., w, h).occlude());
            }
            return view;
        }
        let mut body = rect(slide, lift, w, h);
        if state.tab == Tab::Library {
            body = body.child(self.couch_library_body(l, cx));
        } else if let Some(entry) = state.focused() {
            if collapse < 1. {
                let offset = if state.tab == Tab::Downloads {
                    l.grid_top(collapse) - l.top
                } else {
                    -l.h * 0.32 * collapse
                };
                body = body.child(
                    self.couch_hero(l, entry, cx)
                        .top(px(offset))
                        .opacity(1. - collapse),
                );
            }
            body = body.child(self.couch_cards(l, cx));
        } else {
            body = body.child(self.couch_empty(l, cx));
        }
        view = view.child(body.opacity(0.18 + state.tab_progress * 0.82));
        if collapse < 1. {
            view = view.child(
                self.couch_header(l, cx)
                    .top(px(-110. * s * collapse))
                    .opacity(1. - collapse),
            );
        }
        view.child(self.couch_footer(l, cx))
    }

    pub(super) fn couch_header(&self, l: Layout, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let s = l.scale.min(l.w / 1290.);
        let mid = 56. * s;
        let mut header = rect(0., 0., l.w, 98. * s).child(
            rect(l.pad, mid - 12. * s, 99. * s, 24. * s).child(
                svg()
                    .path("dash-srez.svg")
                    .w(px(99. * s))
                    .h(px(24. * s))
                    .text_color(rgb(WHITE)),
            ),
        );
        let pitch = 166. * s;
        let origin = (l.w - pitch * Tab::NAV.len() as f32) * 0.5;
        let slot = |tab| Tab::NAV.iter().position(|t| *t == tab).unwrap_or(0) as f32;
        let shown = if state.tab == Tab::Store && state.store_slide.is_some() {
            Tab::Home
        } else {
            state.tab
        };
        let prev = slot(state.previous_tab);
        let focus = prev + (slot(shown) - prev) * state.tab_progress;
        for (n, tab) in Tab::NAV.into_iter().enumerate() {
            let selected = shown == tab;
            let color = if selected { WHITE } else { SILVER };
            let unread = if tab == Tab::Friends {
                self.rt.messenger.total_unread()
            } else {
                0
            };
            header = header.child(control(
                format!("tv-tab-{tab:?}"),
                rect(origin + pitch * n as f32, mid - 23. * s, pitch, 46. * s)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(9. * s))
                    .when(unread > 0, |row| {
                        row.child(social::nav_unread(unread, 21. * s))
                    })
                    .when(unread == 0, |row| {
                        row.child(icon(tab_icon(tab), 21. * s, color))
                    })
                    .child(font(
                        tab.name(),
                        18. * s,
                        if selected { MED } else { REG },
                        color,
                    )),
                Press::Switch(tab),
                cx,
            ));
        }
        let marker = (46. + 36. * (focus - focus.round()).abs()) * s;
        if shown != Tab::Store {
            header = header.child(
                rect(
                    origin + pitch * (focus + 0.5) - marker * 0.5,
                    mid + 24. * s,
                    marker,
                    3. * s,
                )
                .rounded_full()
                .bg(rgb(WHITE)),
            );
        }
        let time = jiff::Timestamp::now()
            .to_zoned(jiff::tz::TimeZone::system())
            .strftime("%H:%M")
            .to_string();
        let d = 42. * s;
        let x = l.w - l.pad - d;
        let mut photo = rect(x, mid - d * 0.5, d, d)
            .rounded_full()
            .bg(rgba(0xffffff21))
            .flex()
            .items_center()
            .justify_center();
        photo = if let Some(path) = self.rt.avatar.as_ref() {
            photo.child(art::framed(img(path.clone()), d, d, d * 0.5))
        } else if self.demo {
            photo.child(img("cat.svg").size(px(d)).rounded_full())
        } else {
            photo.child(icon("person", 24. * s, WHITE))
        };
        header
            .child(
                label(x - 110. * s, mid, 88. * s, time, 21. * s, MED, WHITE)
                    .text_align(TextAlign::Right),
            )
            .child(control(
                "tv-account",
                photo.child(cover_outline(d, d, d * 0.5)),
                Press::MainMenu,
                cx,
            ))
    }

    fn couch_hero(&self, l: Layout, entry: &Entry, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let transfer = self.couch_transfer(entry);
        let home = state.tab == Tab::Home;
        let s = l.scale;
        let x = if home {
            l.pad + l.card[0] + l.gap
        } else {
            l.pad
        };
        let (actions_y, meta_y) = hero_baselines(l, home);
        let mark_h = if home {
            l.h * 0.21
        } else {
            (meta_y - 137. * s).max(46. * s)
        };
        let mark_w = (if home { 435. } else { 365. }) * s;
        let mark_y = meta_y - mark_h - if home { 48. * s } else { 26. * s };
        let mut meta = rect(0., meta_y - 16. * s, l.w * 0.74, 32. * s)
            .flex()
            .items_center()
            .gap(px(13. * s));
        let (title, key, store, line) = match entry {
            Entry::Shortcut(tab) => (tab.name(), None, None, String::new()),
            Entry::Game(i, _) => {
                let g = &self.games[*i];
                let status = if let Some(stage) = self.rt.steam_launch_status(&g.uid) {
                    stage
                } else if self.is_playing(g) {
                    "В игре"
                } else if self.rt.starting.contains(&g.uid) {
                    "Запуск…"
                } else if self.transfer_for(g).is_some() {
                    ""
                } else if self.damaged_store_copy(g) {
                    "Файл запуска не найден"
                } else if g.installed() {
                    "Установлена"
                } else {
                    "В библиотеке"
                };
                (
                    g.title.as_str(),
                    Some(g.library_art(Logo)),
                    Some(g.store),
                    status.to_owned(),
                )
            }
            Entry::Offer(listing) => {
                let o = &listing.offer;
                (
                    o.name.as_str(),
                    o.poster,
                    Some(listing.store()),
                    String::new(),
                )
            }
            Entry::Friend(i, store, _) => {
                let f = &self.rt.contacts[*i];
                (
                    f.name.as_str(),
                    None,
                    Some(*store),
                    self.contact_status(*i).0,
                )
            }
            Entry::Download(..) => {
                let Some(t) = transfer else { return div() };
                let line = t
                    .disk
                    .filter(char::is_ascii_alphabetic)
                    .map(|disk| format!("Диск {disk}:"))
                    .unwrap_or_default();
                (
                    t.title.as_str(),
                    self.couch_art(entry).and_then(|a| a.logo),
                    Some(t.target.store()),
                    line,
                )
            }
        };
        if let Some(store) = store {
            meta = meta
                .child(icon(store.icon(), 22. * s, WHITE))
                .child(font(store.label(), 18. * s, MED, WHITE))
                .when(!line.is_empty(), |row| {
                    row.child(font("·", 17. * s, BOLD, SILVER)).child(
                        font(line, 18. * s, MED, SILVER)
                            .max_w(px(l.w * 0.5))
                            .truncate(),
                    )
                });
        }
        if let Entry::Offer(listing) = entry {
            meta = meta.child(storefront::quote_line(
                self.tv_quote(listing),
                None,
                l.w * 0.5,
                s,
                false,
                cx,
            ));
        }
        if let Entry::Game(i, _) = entry {
            let g = &self.games[*i];
            if let Some(time) = play_time(g.time) {
                meta = meta.child(icon("clock", 18. * s, SILVER)).child(font(
                    time,
                    18. * s,
                    MED,
                    WHITE,
                ));
            }
            if let Some((won, total)) = self.active_trophies(*i).filter(|(_, t)| *t > 0) {
                meta = meta.child(icon("trophy", 19. * s, 0xffd685)).child(font(
                    format!("{won} / {total}"),
                    18. * s,
                    MED,
                    WHITE,
                ));
            }
            if let Some(supported) = self.couch_controller(*i) {
                meta = meta.child(controller_icon(supported, 26. * s));
            }
        }
        let width = l.w - x - l.pad;
        let mut actions = rect(0., actions_y - 26. * s, width, 52. * s)
            .flex()
            .items_center()
            .gap(px(32. * s))
            .child(self.command_hint(entry, Pad::A, self.couch_primary(entry), s, true, cx));
        let mut tracking = None;
        if let Some(t) = transfer {
            if state.tab == Tab::Downloads {
                tracking = self.couch_tracking(t, l);
            } else {
                let slot = if home {
                    transfer::Slot::Home
                } else {
                    transfer::Slot::Library
                };
                actions = actions
                    .gap(px(21. * s))
                    .child(self.couch_meter(t, slot, width, s));
            }
        }
        if let Some(extra) = self.couch_extra(entry) {
            let extra = if home { "Действия" } else { extra };
            actions = actions.child(self.command_hint(entry, Pad::X, extra, s, false, cx));
        }
        if let Some(t) = transfer.filter(|_| state.tab == Tab::Downloads && tracking.is_none()) {
            actions = actions.child(self.couch_meter(t, transfer::Slot::Library, width, s));
        }
        if home && matches!(entry, Entry::Game(..)) {
            actions = actions.child(hint(
                Pad::Down,
                "Подробнее",
                self.couch_hints(),
                s,
                false,
                cx,
            ));
        }
        let shift = (1. - state.progress) * s * 14.;
        let mark = if let Entry::Friend(i, ..) = entry {
            let d = mark_h.min(72. * s);
            rect(0., 0., l.w * 0.6, mark_h)
                .child(rect(0., (mark_h - d) * 0.5, d, d).child(self.avatar(*i, d, true)))
                .child(label(
                    d + 18. * s,
                    mark_h * 0.5,
                    l.w * 0.5,
                    title.to_owned(),
                    34. * s,
                    MED,
                    WHITE,
                ))
        } else if let Entry::Game(i, _) = entry {
            let g = &self.games[*i];
            // Text can use the free space in this row without scaling up
            // the normal wordmark or moving the metadata underneath.
            let width = if local_art_fallback(g, Logo) {
                (l.w - x - l.pad).min(680. * s)
            } else {
                mark_w
            };
            library_mark(g, width, mark_h, s, cx)
        } else {
            couch_mark(key, title, mark_w, mark_h, s)
        };
        rect(x, 0., l.w - x, l.h)
            .child(
                mark.top(px(mark_y + shift))
                    .opacity(0.48 + 0.52 * state.progress),
            )
            .child(meta)
            .child(actions)
            .children(tracking)
    }

    pub(super) fn couch_cards(&self, l: Layout, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let outgoing = state.store_slide.as_ref().filter(|t| {
            state.tab == Tab::Store
                && state.filter() == 0
                && !state.filtered()
                && !t.home.is_empty()
        });
        let home = state.tab == Tab::Home || outgoing.is_some();
        let s = l.scale;
        let [cw, ch] = l.card;
        let offset = outgoing.map_or(state.scroll_row, |t| t.offset * (1. - t.open));
        let inset = 31. * s;
        let top = if home {
            l.top
        } else {
            l.grid_top(state.header_collapse)
        };
        let height = if home {
            ch + l.home_growth() * 1.5 + inset
        } else {
            l.h - top - 75. * s
        };
        let mut cards = rect(0., top - inset, l.w, height + inset).overflow_hidden();
        let (first, count) = if home {
            ((offset.floor() as usize).saturating_sub(3), l.cols + 5)
        } else {
            ((offset.floor() as usize) * l.cols, (l.lines + 2) * l.cols)
        };
        let pitch = if home {
            0.
        } else {
            l.grid_pitch(state.header_collapse)
        };
        let entries = outgoing.map_or(&state.rows, |t| &t.home);
        for (n, entry) in entries.iter().enumerate().skip(first).take(count) {
            if matches!(entry, Entry::Download(..)) && self.couch_transfer(entry).is_none() {
                continue;
            }
            if outgoing.is_some()
                && matches!(entry, Entry::Game(i, uid) if self.games.get(*i)
                .is_none_or(|g| g.uid != *uid || !self.public_game(g)))
            {
                continue;
            }
            let selected = if outgoing.is_some() {
                n == 0
            } else {
                state.index() == n && !state.on_folder()
            };
            let focus = if home {
                (1. - (n as f32 - offset).abs()).max(0.)
            } else if selected && state.previous == n {
                1.
            } else if selected {
                state.progress
            } else if n == state.previous {
                1. - state.progress
            } else {
                0.
            };
            let base_y = inset + ((n / l.cols) as f32 - offset) * pitch;
            let (x, y, w, h) = if home {
                let [x, w, h] = home_slot(l, offset, n);
                (x, inset, w, h)
            } else {
                let grow = 3. * s * focus;
                let x = l.pad + (n % l.cols) as f32 * (cw + l.gap);
                let y = base_y;
                let grow_y = grow * ch / cw;
                (x - grow, y - grow_y, cw + grow * 2., ch + grow_y * 2.)
            };
            if x + w < 0. || x >= l.w || y + h < 0. || y >= height + inset {
                continue;
            }
            // The navigation row must never expose the middle of a poster.
            // Fade only in the free margin, keeping the focus halo intact.
            let alpha = if home {
                1.
            } else {
                let free = height + inset - base_y - ch;
                if y < 0. || y + h > height + inset {
                    continue;
                }
                smooth_opacity((free + 0.01) / (9. * s)) * smooth_opacity(base_y / inset)
            };
            let r = if home { 12. * s } else { 11. * s };
            // Save the actual focused poster, including folder headers, scrolling
            // and in-flight focus growth. The launch can reorder the Home rail.
            if selected && state.card.is_none() && outgoing.is_none() {
                if let Entry::Game(i, _) = entry {
                    state.painted_tile.set(Some((*i, [x, top - inset + y, w, h, r])));
                }
            }
            let mut item = rect(x, y, w, h).opacity(alpha);
            if selected && !home {
                item = item.child(glow(w, h, r, s));
            }
            let tracking = selected
                && state.tab == Tab::Downloads
                && state.header_collapse < 0.1
                && self
                    .couch_transfer(entry)
                    .is_some_and(|t| self.couch_has_chart(t, l));
            let cover = self
                .couch_card(entry, [w, h], r, s, tracking, home, cx)
                .opacity(if selected && !home {
                    1.
                } else {
                    0.88 + 0.12 * focus
                });
            if outgoing.is_some() {
                cards = cards.child(item.child(cover));
                continue;
            }
            cards = cards.child(control(
                format!("tv-card-{:?}-{n}", state.tab),
                item.child(cover),
                self.select_entry(n, entry),
                cx,
            ));
        }
        if home && !entries.is_empty() {
            cards = cards.child(home_ring(l, offset, inset));
        }
        cards
    }

    fn couch_card(
        &self,
        entry: &Entry,
        [w, h]: [f32; 2],
        r: f32,
        s: f32,
        tracking: bool,
        home: bool,
        cx: &Cx,
    ) -> Div {
        let mut card = rect(0., 0., w, h)
            .rounded(px(r))
            .overflow_hidden()
            .bg(rgb(0x22262f));
        match entry {
            Entry::Shortcut(tab) => {
                let symbol = if *tab == Tab::Home {
                    "dash_outline"
                } else {
                    tab_icon(*tab)
                };
                card = card
                    .bg(rgba(0x090b105e))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(symbol, w * 0.49, WHITE));
            }
            Entry::Game(i, _) => {
                let g = &self.games[*i];
                card = card.child(if home {
                    home_poster(g, w, h, r)
                } else {
                    library_poster(g, w, h, r)
                });
                let transfer = self.couch_transfer(entry);
                if let Some(meter) = transfer.and_then(|t| transfer::poster_meter(t, w, h, s)) {
                    card = card.child(meter);
                }
                if self.rt.couch.tab == Tab::Library || transfer.is_some() {
                    let status = if self.couch_splash_uid() == Some(g.uid.as_str()) {
                        None
                    } else if self.rt.starting.contains(&g.uid) || self.is_playing(g) {
                        Some(("game", GREEN))
                    } else if let Some(t) = transfer {
                        Some(transfer::badge(t))
                    } else if !g.installed() {
                        Some(("download", WHITE))
                    } else if g.favorite {
                        Some(("heart_on", WHITE))
                    } else {
                        None
                    };
                    if let Some((symbol, color)) = status {
                        card = card.child(
                            rect(w - 34. * s, 8. * s, 26. * s, 26. * s)
                                .rounded_full()
                                .bg(rgba(0x101217c4))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(symbol, 14. * s, color)),
                        );
                    }
                }
            }
            Entry::Offer(listing) => {
                card = card
                    .child(self.tv_poster(listing, w, h, r, s))
                    .child(
                        rect(7. * s, 7. * s, 27. * s, 27. * s)
                            .rounded_full()
                            .bg(rgba(0x080a10da))
                            .child(glyph(
                                5. * s,
                                13.5 * s,
                                listing.store().icon(),
                                17. * s,
                                WHITE,
                            )),
                    )
                    .child(fade(w, h, 0., 0x080a10ff, 0x080a1000, 0.42))
                    .child(
                        self.tv_offer_price(listing, w - 16. * s, s * 0.82, cx)
                            .left(px(8. * s))
                            .top(px(h - 40. * s)),
                    );
            }
            Entry::Friend(i, store, _) => {
                let f = &self.rt.contacts[*i];
                let diam = (h * 0.62).min(w * 0.24);
                let x = diam + 35. * s;
                let starred = self.friend_starred(*i);
                let icons = if starred { 62. } else { 38. } * s;
                let unread = self.friend_unread(*i);
                let badge_scale = (1.15 * s).min(h / 90.);
                let status_end = w - 15. * s;
                let reserve = if unread > 0 { 54. * badge_scale } else { 0. };
                let (status, color) = self.contact_status(*i);
                let tint = if f.availability.online() {
                    0x273342
                } else {
                    0x242934
                };
                card = card
                    .bg(linear_gradient(
                        120.,
                        linear_color_stop(rgb(tint), 0.),
                        linear_color_stop(rgb(0x191c24), 1.),
                    ))
                    .child(
                        rect(17. * s, (h - diam) * 0.5, diam, diam)
                            .child(self.avatar(*i, diam, true)),
                    )
                    .child(label(
                        x,
                        h * 0.39,
                        w - x - icons,
                        f.name.clone(),
                        20. * s,
                        MED,
                        WHITE,
                    ))
                    .child(label(
                        x,
                        h * 0.65,
                        status_end - reserve - x,
                        status,
                        16. * s,
                        MED,
                        color,
                    ))
                    .when(unread > 0, |card| {
                        card.child(social::unread_pill(
                            status_end,
                            h * 0.65,
                            badge_scale,
                            unread,
                        ))
                    })
                    .child(glyph(w - 32. * s, h * 0.39, store.icon(), 16. * s, SILVER))
                    .when(starred, |card| {
                        card.child(glyph(w - 56. * s, h * 0.39, "star_on", 17. * s, 0xffd184))
                    });
            }
            Entry::Download(_, target) => {
                let Some(t) = self.couch_transfer(entry) else {
                    return card;
                };
                let edge = 14. * s;
                let thumb = (w * 0.36).min((h - 2. * edge) / 1.5);
                let art = if let Some(g) = self
                    .download_game(t)
                    .and_then(|i| self.games.get(i))
                    .filter(|g| !self.hidden(g))
                {
                    library_poster(g, thumb, thumb * 1.5, 9. * s)
                } else {
                    div()
                        .size_full()
                        .rounded(px(9. * s))
                        .bg(rgba(0xffffff0d))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("download", 32. * s, SILVER))
                };
                let x = thumb + 2. * edge;
                let width = w - x - edge;
                card = card
                    .child(rect(edge, (h - thumb * 1.5) * 0.5, thumb, thumb * 1.5).child(art))
                    .child(glyph(x, h * 0.18, target.store().icon(), 17. * s, SILVER))
                    .child(label(
                        x + 24. * s,
                        h * 0.18,
                        width - 24. * s,
                        target.store().label(),
                        15. * s,
                        MED,
                        SILVER,
                    ))
                    .child(
                        rect(x, h * 0.275, width, h * 0.26)
                            .overflow_hidden()
                            .line_clamp(2)
                            .text_size(px((19. * s).min(h * 0.099)))
                            .line_height(px((23. * s).min(h * 0.124)))
                            .font_weight(MED)
                            .text_color(rgb(WHITE))
                            .child(display_text(t.title.clone())),
                    );
                if tracking {
                    let owner = if self.rt.installs.contains(&t.target) {
                        "DASH"
                    } else {
                        t.target.store().label()
                    };
                    return card
                        .child(label(
                            x,
                            h * 0.69,
                            width,
                            "Управление",
                            15. * s,
                            REG,
                            SILVER,
                        ))
                        .child(label(x, h * 0.82, width, owner, 17. * s, MED, WHITE))
                        .child(cover_outline(w, h, r));
                }
                if t.applying_changes() {
                    use crate::view::hub::activity;
                    let progress = transfer::fraction(t);
                    let line = (20. * s).min(h * if progress.is_some() { 0.112 } else { 0.14 });
                    card = card.child(
                        rect(x, h * 0.55, width, 2. * line)
                            .overflow_hidden()
                            .line_clamp(2)
                            .text_size(px((16. * s).min(line * 0.84)))
                            .line_height(px(line))
                            .font_weight(MED)
                            .text_color(rgb(SILVER))
                            .child(self.couch_transfer_label(t)),
                    );
                    if let Some(p) = progress {
                        card = card
                            .child(label(
                                x, h * 0.835, width, transfer::percentage(t, p),
                                (16. * s).min(h * 0.1), MED, activity::FILES,
                            ))
                            .child(
                                rect(x, h * 0.92, width, 4. * s)
                                    .rounded_full()
                                    .bg(rgb(0x404552))
                                    .child(rect(0., 0., width * p, 4. * s)
                                        .rounded_full()
                                        .bg(rgb(activity::FILES))),
                            );
                    }
                    return card.child(cover_outline(w, h, r));
                }
                card = card.child(label(
                    x,
                    h * 0.60,
                    width,
                    self.couch_transfer_label(t),
                    16. * s,
                    MED,
                    SILVER,
                ));
                let scheduled = self.download_section(t, library::now())
                    == crate::view::hub::Section::Scheduled;
                if let Some(p) = transfer::fraction(t).filter(|_| !scheduled) {
                    let color = transfer::accent(t.phase);
                    let pct_w = 69. * s;
                    card = card
                        .child(label(
                            x,
                            h * 0.72,
                            pct_w,
                            transfer::percentage(t, p),
                            18. * s,
                            MED,
                            color,
                        ))
                        .child(
                            rect(x, h * 0.84, width, 5. * s)
                                .rounded_full()
                                .bg(rgb(0x404552))
                                .child(
                                    rect(0., 0., width * p, 5. * s)
                                        .rounded_full()
                                        .bg(rgb(color)),
                                ),
                        );
                    if let Some(eta) = self
                        .couch_eta(t)
                        .filter(|text| text.chars().count() as f32 * 7.8 * s <= width - pct_w)
                    {
                        card = card.child(
                            label(
                                x + pct_w,
                                h * 0.72,
                                width - pct_w,
                                eta,
                                14. * s,
                                MED,
                                SILVER,
                            )
                            .text_align(TextAlign::Right),
                        );
                    }
                } else if let Some(detail) = self.couch_transfer_detail(t) {
                    card = card.child(label(
                        x,
                        h * 0.76,
                        width,
                        detail,
                        15. * s,
                        MED,
                        transfer::accent(t.phase),
                    ));
                }
            }
        }
        if matches!(entry, Entry::Game(..) | Entry::Offer(..)) {
            card
        } else {
            card.child(cover_outline(w, h, r))
        }
    }

    pub(super) fn couch_footer(&self, l: Layout, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        if state.hub_preview() {
            return self.couch_hub_footer(l, cx);
        }
        if state.tab == Tab::Library {
            return self.couch_library_footer(l, cx);
        }
        let s = l.scale.min(l.w / 1290.);
        let hints = self.couch_hints();
        let slide = state
            .store_slide
            .as_ref()
            .filter(|_| state.store_preview() || state.shelf().is_some());
        let shown = slide.map_or(
            state.tab,
            |t| if t.open < 0.5 { Tab::Home } else { Tab::Store },
        );
        let filter = if state.filter() == 0 {
            "Фильтр"
        } else {
            state.tab.filters()[state.filter()]
        };
        let compact = slide.map_or(
            state.header_collapse >= 1. || state.shelf().is_some(),
            |_| shown == Tab::Store,
        );
        let focused = state.focused().filter(|entry| {
            compact
                && (!matches!(entry, Entry::Download(..)) || self.couch_transfer(entry).is_some())
        });
        let mut left = row().gap(px(24. * s));
        if compact && shown == Tab::Store && state.tab == Tab::Home {
            left = left.child(hint(Pad::A, "Об игре", hints, s, false, cx));
        } else if let Some(entry) = focused {
            left = left.child(self.command_hint(
                entry,
                Pad::A,
                self.couch_primary(entry),
                s,
                false,
                cx,
            ));
        }
        left = left.child(hint(Pad::Y, filter, hints, s, false, cx));
        if matches!(shown, Tab::Library | Tab::Store) {
            left = left.child(hint(Pad::Back, "Поиск", hints, s, false, cx));
        }
        if shown == Tab::Store {
            left = left.child(hint(Pad::X, "Желаемое", hints, s, false, cx));
        } else if let Some(entry) = focused {
            if let Some(extra) = self.couch_extra(entry) {
                left = left.child(self.command_hint(entry, Pad::X, extra, s, false, cx));
            }
        }
        let back = if shown == Tab::Home {
            "Выйти из Big Picture"
        } else if state.filtered() {
            "Сбросить поиск"
        } else {
            "Назад"
        };
        let mut footer = rect(l.pad, l.h - 63. * s, l.w - l.pad * 2., 44. * s)
            .opacity(slide.map_or(1., |t| {
                0.66 + 0.34 * smooth_opacity((t.open - 0.5).abs() * 5.)
            }))
            .flex()
            .items_center()
            .justify_between()
            .child(left);
        let note = if state.filtered() {
            format!("«{}»", state.query())
        } else if state.tab == Tab::Downloads {
            self.rt.transfer_msg.clone()
        } else if let Some(Entry::Game(i, _)) = focused {
            self.games[*i].title.clone()
        } else {
            String::new()
        };
        let transfer = focused.and_then(|entry| self.couch_transfer(entry));
        if let Some(t) = transfer.filter(|_| state.tab != Tab::Downloads || note.is_empty()) {
            footer = footer.child(self.couch_meter(t, transfer::Slot::Footer, l.w - l.pad * 2., s));
        } else if !note.is_empty() {
            footer = footer.child(
                font(note, 16. * s, MED, SILVER)
                    .max_w(px((l.w - 1040. * s).max(0.)))
                    .truncate(),
            );
        }
        footer.child(
            row()
                .gap(px(32. * s))
                .child(hint(Pad::Start, "Меню", hints, s, false, cx))
                .child(hint(Pad::B, back, hints, s, false, cx)),
        )
    }
}

pub(super) fn library_mark(g: &Game, w: f32, h: f32, s: f32, cx: &Cx) -> Div {
    if !local_art_fallback(g, Logo) {
        return couch_mark(Some(g.library_art(Logo)), &g.title, w, h, s);
    }
    // Keep the text in its own column even when the icon cannot be decoded.
    let side = (0.82 * h).min(0.2 * w).min(96. * s);
    let x = side + (18. * s).min(side * 0.3);
    let width = w - x;
    let mut size = (44. * s).min(h * 0.73);
    while size > 16. * s {
        let rows = product_page::lines(&g.title, width, size, BOLD, cx);
        if rows as f32 * size * 1.15 <= h {
            break;
        }
        size *= 0.9;
    }
    rect(0., 0., w, h)
        .overflow_hidden()
        .child(
            rect(0., (h - side) * 0.5, side, side)
                .child(local_game_icon(g, side, side * 0.18)),
        )
        .child(
            rect(x, 0., width, h).flex().items_center().child(
                font(g.title.clone(), size, BOLD, WHITE)
                    .w_full()
                    .whitespace_normal()
                    .line_height(px(size * 1.15)),
            ),
        )
}

pub(super) fn couch_mark(key: Option<&'static str>, title: &str, w: f32, h: f32, s: f32) -> Div {
    let title = title.to_owned();
    let size = (w / (title.chars().count().max(1) as f32 * 0.55)).clamp(26. * s, 48. * s);
    let text = move || label(0., h * 0.5, w, title.clone(), size, BOLD, WHITE);
    let mut mark = rect(0., 0., w, h);
    if let Some(key) = key.filter(|key| has_wide_art(key) && art::has_logo(key)) {
        let (width, height) = art::logo_ratio(key)
            .map(|ratio| fit_logo(w, h, ratio))
            .unwrap_or((w, h));
        mark = mark.child(
            picture(key, art::Kind::Logo, width, height, 0.)
                .with_loading({
                    let text = text.clone();
                    move || text().into_any_element()
                })
                .with_fallback(move || text().into_any_element())
                .absolute()
                .left_0()
                .top(px((h - height) * 0.5)),
        );
    } else {
        mark = mark.child(text());
    }
    mark
}
