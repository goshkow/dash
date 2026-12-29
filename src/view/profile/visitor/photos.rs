use super::*;
use crate::profile::{
    gallery::{Item, Kind},
    gallery_state::{Action, State},
};
use crate::view::product_page::loading_tile;

const GAP: f32 = 12.;
const INSET: f32 = 20.;
const HEAD: f32 = 88.;

fn grid(width: f32, kind: Kind) -> (usize, f32, f32) {
    let columns = ((width + GAP) / 206.).floor().clamp(1., 5.) as usize;
    let w = ((width + GAP) / columns as f32 - GAP).floor();
    let h = match kind {
        Kind::Screenshots => w * 9. / 16.,
        Kind::Artwork => w,
    };
    (columns, w, h.round())
}

fn control(tile: Div, id: String, s: &State, action: Action, cx: &mut Cx) -> Button {
    let ticket = s.ticket;
    tile.id(id)
        .cursor_pointer()
        .active(|el| el.opacity(0.8))
        .on_click(cx.listener(move |me, _, _, cx| {
            me.album_action(ticket, action, cx);
        }))
}

fn pager(mut d: Div, x: f32, y: f32, s: &State, id: &str, cx: &mut Cx) -> Div {
    for (forward, name, left) in [(false, "left", x), (true, "right", x + 44.)] {
        let tile = rect(left, y, 36., 36.)
            .rounded(px(7.))
            .bg(rgba(0xffffff1c))
            .child(glyph(9., 18., name, 18., WHITE));
        d = if s.can_step(forward) {
            d.child(
                control(tile, format!("{id}-{name}"), s, Action::Step(forward), cx)
                    .hover(|el| el.bg(rgba(0xffffff38))),
            )
        } else {
            d.child(tile.opacity(0.35))
        };
    }
    d
}

fn photo(item: &Item, w: f32, h: f32, full: bool, motion: bool) -> Div {
    let radius = 7.;
    let frame = rect(0., 0., w, h)
        .rounded(px(radius))
        .overflow_hidden()
        .bg(rgb(0x0d1014));
    let fit = if full {
        ObjectFit::Contain
    } else {
        ObjectFit::Cover
    };
    #[cfg(feature = "previews")]
    if item.thumbnail.is_empty() {
        if let Some(&(key, _, news)) =
            crate::profile::gallery_state::SAMPLE.get(item.id.saturating_sub(1) as usize)
        {
            let image = news.map(News).unwrap_or(if full { Hero } else { Small });
            return frame.child(picture(key, image, w, h, radius).object_fit(fit));
        }
    }
    let url = if full { &item.image } else { &item.thumbnail };
    if url.is_empty() && full {
        return frame.child(loading_tile(w, h, radius, motion));
    }
    let key = (url.clone(), full && motion);
    let fallback = (item.thumbnail.clone(), false);
    let image = img(move |window: &mut Window, cx: &mut App| {
        if full {
            match wardrobe::cached_photo(&key, window, cx) {
                Some(Err(_)) => {}
                other => return other,
            }
        }
        wardrobe::cached(&fallback, window, cx)
    });
    frame.child(
        art::framed(image, w, h, radius)
            .object_fit(fit)
            .id(format!("steam-photo-{full}-{}", item.id))
            .with_loading(move || loading_tile(w, h, radius, motion).into_any_element())
            .with_fallback(move || {
                let mut d =
                    rect(0., 0., w, h).child(glyph((w - 20.) / 2., h / 2., "grid", 20., MUTED));
                if full {
                    d = d.child(
                        label(
                            0.,
                            h / 2. + 32.,
                            w,
                            "Изображение недоступно",
                            15.,
                            REG,
                            MUTED,
                        )
                        .text_align(TextAlign::Center),
                    );
                }
                d.into_any_element()
            }),
    )
}

fn retry(s: &State, x: f32, y: f32, cx: &mut Cx) -> Button {
    let d = rect(x, y, 136., 36.)
        .rounded(px(8.))
        .bg(rgba(0xffffff1c))
        .child(glyph(13., 18., "refresh", 16., WHITE))
        .child(label(39., 18., 93., "Повторить", 14., MED, WHITE));
    control(d, "photo-retry".into(), s, Action::Retry, cx).hover(|el| el.bg(rgba(0xffffff38)))
}

fn caption(item: &Item) -> &str {
    if !item.title.is_empty() {
        &item.title
    } else if !item.game.is_empty() {
        &item.game
    } else {
        &item.date
    }
}

impl Launcher {
    pub(super) fn album_view(
        &self,
        page: Div,
        s: &State,
        profile: &Details,
        w: f32,
        h: f32,
        inset: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let viewing = s.selected.is_some();
        let frame = (w - 24.).min(if viewing { 1500. } else { 1110. });
        let width = frame - 2. * INSET;
        let x = ((w - frame) / 2.).floor();
        let panel = profile.panel.unwrap_or(SURFACE);
        let mut d = rect(x, 0., frame, h)
            .bg(rgba((panel << 8) | 0xec))
            .child(fade(frame, HEAD + inset, 100., rgba_tint(profile), 0, 0.72))
            .child(profile_back("album-back", INSET, inset + 25., cx));
        let top = inset + HEAD;
        let data = s.result.as_ref().and_then(|res| res.as_ref().ok());
        let focus = s.selected.and_then(|i| Some((i, data?.items.get(i)?)));
        let mut label_text = profile.name.clone();
        if let Some((_, item)) = focus {
            if !item.game.is_empty() && !item.title.is_empty() && item.game != item.title {
                label_text.push_str("  ·  ");
                label_text.push_str(&item.game);
            }
        }
        let title = focus
            .map(|(_, item)| caption(item))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| s.kind.label());
        let left = INSET + BACK_SPACE;
        let space = frame - left - INSET - 186.;
        d = d
            .child(label(left, inset + 28., space, label_text, 14., REG, INK))
            .child(label(
                left,
                inset + 54.,
                space,
                title.to_owned(),
                22.,
                MED,
                WHITE,
            ));
        let page_label = if let (Some((i, _)), Some(list)) = (focus, data) {
            format!("{} из {}", i + 1, list.items.len())
        } else {
            format!("Стр. {}", s.number)
        };
        d = d.child(
            label(
                frame - INSET - 176.,
                inset + 44.,
                82.,
                page_label,
                14.,
                REG,
                WHITE,
            )
            .text_align(TextAlign::Right),
        );
        d = pager(d, frame - INSET - 80., inset + 26., s, "album", cx);
        let motion = self.rt.decorations.showcase_motion;
        let mut bottom = top;
        if let Some((i, item)) = focus {
            let show_strip = h - top >= 344. && data.is_some_and(|p| p.items.len() > 1);
            let photo_h = (h - top - if show_strip { 109. } else { 26. }).max(192.);
            if let Some(error) = s.detail_error {
                d = d
                    .child(empty(INSET, top, width, "grid", "Снимок недоступен", error))
                    .child(retry(s, INSET, top + 119., cx));
            } else {
                d = d.child(
                    photo(item, width, photo_h, true, motion)
                        .left(px(INSET))
                        .top(px(top)),
                );
            }
            bottom += photo_h + 14.;
            if show_strip {
                let items = &data.unwrap().items;
                let date_w = if item.date.is_empty() { 0. } else { 158. };
                let count = (((width - date_w + 8.) / 100.).floor() as usize)
                    .clamp(1, 11)
                    .min(items.len());
                let start = i.saturating_sub(count / 2).min(items.len() - count);
                for j in start..start + count {
                    let mut tile = rect(INSET + (j - start) as f32 * 100., bottom, 92., 56.)
                        .rounded(px(9.))
                        .child(
                            photo(&items[j], 86., 50., false, false)
                                .left(px(3.))
                                .top(px(3.)),
                        );
                    if j == i {
                        tile = tile.border_1().border_color(rgb(WHITE));
                        d = d.child(tile);
                    } else {
                        d = d.child(
                            control(
                                tile.opacity(0.65),
                                format!("film-{j}"),
                                s,
                                Action::Pick(j),
                                cx,
                            )
                            .hover(|el| el.opacity(1.)),
                        );
                    }
                }
                if date_w > 0. {
                    d = d.child(
                        label(
                            frame - INSET - date_w,
                            bottom + 28.,
                            date_w,
                            item.date.clone(),
                            14.,
                            REG,
                            INK,
                        )
                        .text_align(TextAlign::Right),
                    );
                }
                bottom += 56.;
            }
        } else if let Some(Err(error)) = s.result.as_ref() {
            d = d
                .child(empty(
                    INSET,
                    top,
                    width,
                    "grid",
                    "Не удалось загрузить страницу",
                    error,
                ))
                .child(retry(s, INSET, top + 119., cx));
            bottom += 156.;
        } else if data.is_some_and(|p| p.items.is_empty()) {
            d = d.child(empty(
                INSET,
                top,
                width,
                "grid",
                "Нет доступных публикаций",
                "Здесь видны только открытые материалы Steam.",
            ));
            bottom += 105.;
        } else {
            let (cols, tw, th) = grid(width, s.kind);
            let titles = data.is_none_or(|p| p.items.iter().any(|item| !caption(item).is_empty()));
            let tile_h = th + if titles { 32. } else { 0. };
            let n = data.map_or(cols * 3, |p| p.items.len());
            for i in 0..n {
                let y = top + (i / cols) as f32 * (tile_h + GAP);
                if y + tile_h < self.scroll - 16. || y > self.scroll + h + 16. {
                    continue;
                }
                let x = INSET + (i % cols) as f32 * (tw + GAP);
                let Some(item) = data.and_then(|p| p.items.get(i)) else {
                    d = d.child(loading_tile(tw, tile_h, 7., motion).left(px(x)).top(px(y)));
                    continue;
                };
                let mut tile = rect(x, y, tw, tile_h)
                    .rounded(px(7.))
                    .overflow_hidden()
                    .bg(rgba(0x00000055))
                    .child(photo(item, tw, th, false, motion));
                if titles {
                    tile = tile.child(label(
                        9.,
                        th + 16.,
                        tw - 18.,
                        caption(item).to_owned(),
                        13.,
                        REG,
                        WHITE,
                    ));
                }
                d = d.child(
                    control(tile, format!("shot-{}", item.id), s, Action::Pick(i), cx)
                        .hover(|el| el.bg(rgba(0xffffff1e))),
                );
            }
            bottom += n.div_ceil(cols) as f32 * (tile_h + GAP);
            if bottom > h && (s.number > 1 || s.can_step(true)) {
                d = pager(d, frame - INSET - 80., bottom, s, "album-end", cx);
                bottom += 36.;
            }
        }
        let depth = h.max(bottom + INSET);
        (page.child(d.h(px(depth))), depth)
    }
}

fn rgba_tint(profile: &Details) -> u32 {
    (profile.accent.unwrap_or(0x7db5d9) << 8) | 0x57
}
