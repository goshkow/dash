//! A paged grid for the player's own captures. The selected tile expands into
//! the viewer; both input and layout use PhotoAlbum::columns for navigation.
use super::*;
use crate::captures::{self as files, gallery::State, Capture, PAGE_SIZE};

struct Frame {
    scale: f32,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    columns: usize,
    gap: f32,
}

impl Frame {
    fn new(l: Layout, count: usize) -> Self {
        let scale = l.scale.min(l.h / 760.).min(l.w / 1270.);
        let columns = PhotoAlbum::columns(count);
        let rows = count.clamp(1, PAGE_SIZE).div_ceil(columns);
        let gap = 19. * scale;
        let available = l.h - 194. * scale;
        let max_h = (available + gap) / rows as f32 - gap;
        let max_w = (l.w - 2. * l.pad + gap) / columns as f32 - gap;
        let width = max_w.min(max_h * 1.98);
        let height = max_h.min(width * 0.62);
        let left = (l.w - (width + gap) * columns as f32 + gap) * 0.5;
        let top = (l.h - (height + gap) * rows as f32 + gap) * 0.5;
        Self {
            scale,
            left,
            top,
            width,
            height,
            columns,
            gap,
        }
    }
    fn tile(&self, n: usize) -> [f32; 4] {
        [
            self.left + (self.width + self.gap) * (n % self.columns) as f32,
            self.top + (self.height + self.gap) * (n / self.columns) as f32,
            self.width,
            self.height,
        ]
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn photo_grid_clears_the_heading_and_buttons_on_televisions_and_small_windows() {
    for (w, h) in [
        (960., 600.),
        (1280., 720.),
        (3440., 1440.),
        (3840., 2160.),
        (900., 820.),
    ] {
        for count in 1..=PAGE_SIZE + 1 {
            let l = Layout::new(w, h, Tab::Library);
            let frame = Frame::new(l, count);
            for n in 0..count.min(PAGE_SIZE) {
                let [x, y, width, height] = frame.tile(n);
                assert!(x >= l.pad - 0.01 && x + width <= w - l.pad + 0.01);
                assert!(y > 68. * frame.scale && y + height < h - 72. * frame.scale);
                assert!(width > 0. && height > 0.);
            }
        }
    }
}

fn action(a: &PhotoAlbum, key: Pad, node: Div, cx: &mut Cx) -> Button {
    control(
        format!("tv-photo-{}-{key:?}", a.ticket),
        node,
        Press::Photo(a.ticket, PhotoPress::Button(key)),
        cx,
    )
}

fn image(
    demo: bool,
    photo: &Capture,
    position: usize,
    w: f32,
    h: f32,
    r: f32,
    s: f32,
    full: bool,
) -> Div {
    let poster = if demo {
        let kind = [News(1), News(0), Hero, News(2)][position % 4];
        picture("cyberpunk", kind, w, h, r).object_fit(if full {
            ObjectFit::Contain
        } else {
            ObjectFit::Cover
        })
    } else if full {
        files::preview(photo, w, h, r)
    } else {
        files::thumbnail(photo, w, h, r)
    };
    let thumb = (full && !demo).then(|| photo.clone());
    let placeholder = move |error: bool| {
        let mut d = rect(0., 0., w, h)
            .rounded(px(r))
            .bg(rgb(0x1c212b))
            .child(glyph(
                (w - 26. * s) * 0.5,
                h * 0.5,
                if error { "info" } else { "grid" },
                26. * s,
                MUTED,
            ));
        if error && full {
            d = d.child(
                label(
                    0.,
                    h * 0.5 + 42. * s,
                    w,
                    "Снимок недоступен",
                    18. * s,
                    REG,
                    SILVER,
                )
                .text_align(TextAlign::Center),
            );
        }
        d.into_any_element()
    };
    rect(0., 0., w, h)
        .rounded(px(r))
        .overflow_hidden()
        .bg(rgb(NIGHT))
        .child(
            poster
                .id((
                    if full {
                        "tv-large-photo"
                    } else {
                        "tv-thumb-photo"
                    },
                    position,
                ))
                .with_loading(move || match &thumb {
                    Some(photo) => files::thumbnail(photo, w, h, r)
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                    None => placeholder(false),
                })
                .with_fallback(move || placeholder(true)),
        )
}

fn source(local: bool, s: f32) -> Div {
    if local {
        div().w(px(60. * s)).h(px(15. * s)).child(
            svg()
                .path("dash-srez.svg")
                .size_full()
                .text_color(rgb(WHITE)),
        )
    } else {
        row()
            .gap(px(7. * s))
            .child(icon("steam", 18. * s, WHITE))
            .child(font("Steam", 16. * s, MED, WHITE))
    }
}

impl Launcher {
    pub(super) fn couch_photos_view(&self, l: Layout, a: &PhotoAlbum, cx: &mut Cx) -> Div {
        let game = &self.games[a.index()];
        let gallery = &a.gallery;
        let batch = match &gallery.state {
            State::Ready(b) => Some(b),
            _ => None,
        };
        let count = batch.map_or(0, |b| b.total);
        let frame = Frame::new(l, count);
        let s = frame.scale;
        let full = gallery.selected.is_some();
        let hints = self.couch_hints();
        let w = l.w - l.pad * 2.;
        let pos = gallery.page * PAGE_SIZE;
        let item = batch.and_then(|b| b.rows.get(a.cursor));
        let progress = a.zoom * a.zoom * (3. - 2. * a.zoom);
        let mut view = rect(0., 0., l.w, l.h).bg(rgb(NIGHT)).overflow_hidden();
        let key = game.library_art(Soft);
        if key != "custom" && progress < 1. {
            view = view
                .child(
                    picture(key, Soft, l.w, l.h, 0.)
                        .absolute()
                        .top_0()
                        .left_0()
                        .opacity(0.26 * (1. - progress)),
                )
                .child(fade(l.w, l.h, 0., 0x101217ed, 0x10121711, 0.75));
        }
        let title = rect(l.pad, 15. * s, w, 50. * s)
            .child(
                rect(0., 15. * s, 95. * s, 23. * s).child(
                    svg()
                        .path("dash-srez.svg")
                        .size_full()
                        .text_color(rgb(WHITE)),
                ),
            )
            .child(rect(118. * s, 13. * s, 1., 25. * s).bg(rgba(0xffffff47)))
            .child(label(
                142. * s,
                25. * s,
                149. * s,
                "Скриншоты",
                21. * s,
                MED,
                WHITE,
            ))
            .child(label(
                292. * s,
                25. * s,
                w - 585. * s,
                game.title.clone(),
                20. * s,
                MED,
                SILVER,
            ));
        let mut nav = row().gap(px(15. * s));
        if let Some(b) = batch.filter(|b| !b.rows.is_empty()) {
            let (left, right, number, max, prev, next) = if full {
                (
                    Pad::Left,
                    Pad::Right,
                    pos + a.cursor + 1,
                    b.total,
                    gallery.neighbor(false).is_some(),
                    gallery.neighbor(true).is_some(),
                )
            } else {
                (
                    Pad::LT,
                    Pad::RT,
                    gallery.page + 1,
                    b.total.div_ceil(PAGE_SIZE),
                    gallery.page > 0,
                    b.more,
                )
            };
            if max > 1 {
                let key = |button, enabled, cx: &mut Cx| {
                    let node = cap(button, hints, s, false);
                    if enabled {
                        action(a, button, node, cx).into_any_element()
                    } else {
                        node.opacity(0.28).into_any_element()
                    }
                };
                nav = nav
                    .child(key(left, prev, cx))
                    .child(font(format!("{number} / {max}"), 18. * s, MED, WHITE))
                    .child(key(right, next, cx));
            }
        }
        view = view.child(
            title.child(
                div()
                    .absolute()
                    .right_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .child(nav),
            ),
        );
        if let Some(batch) = batch.filter(|b| !b.rows.is_empty()) {
            if progress < 1. {
                let mut grid = rect(0., 0., l.w, l.h).opacity(1. - progress);
                for (i, p) in batch.rows.iter().enumerate() {
                    let [x, y, width, height] = frame.tile(i);
                    let radius = 13. * s;
                    let distance = (a.focus.0 - (i % frame.columns) as f32)
                        .hypot(a.focus.1 - (i / frame.columns) as f32);
                    let tile = rect(x, y, width, height)
                        .child(image(
                            self.demo,
                            p,
                            pos + i,
                            width,
                            height,
                            radius,
                            s,
                            false,
                        ))
                        .when(distance > 0., |d| {
                            d.child(
                                rect(0., 0., width, height)
                                    .rounded(px(radius))
                                    .opacity(distance.min(1.))
                                    .bg(rgba(0x0a101833)),
                            )
                        });
                    grid = grid.child(control(
                        format!("tv-photo-{}-{i}", a.ticket),
                        tile,
                        Press::Photo(a.ticket, PhotoPress::Pick(i)),
                        cx,
                    ));
                }
                view = view.child(grid.child(shot_outline(
                    frame.left + (frame.width + frame.gap) * a.focus.0,
                    frame.top + (frame.height + frame.gap) * a.focus.1,
                    frame.width,
                    frame.height,
                    13. * s,
                    s,
                )));
            }
        } else if a.slide.frames().next().is_none() {
            let (title, note) = match &gallery.state {
                State::Error(e) => ("Снимки недоступны", (*e).to_string()),
                State::Ready(_) if gallery.page > 0 => (
                    "Альбом изменился",
                    "Обновите список, чтобы увидеть последние снимки.".to_string(),
                ),
                State::Ready(_) => {
                    let note = if self.rt.prefs.disable_overlay {
                        "Включите оверлей в настройках DASH, чтобы делать снимки в игре."
                            .to_string()
                    } else {
                        format!(
                            "В игре нажмите {}, затем F4 и выберите «Сделать снимок».",
                            self.rt.prefs.overlay_shortcut.label()
                        )
                    };
                    ("Пока нет скриншотов", note)
                }
                _ => ("Загружаем снимки…", String::new()),
            };
            let mid = l.h * 0.5;
            view = view
                .child(glyph(
                    l.w * 0.5 - 24. * s,
                    mid - 62. * s,
                    "grid",
                    48. * s,
                    ICE,
                ))
                .child(
                    label(l.pad, mid, w, title, 31. * s, BOLD, WHITE).text_align(TextAlign::Center),
                )
                .child(
                    label(l.pad, mid + 46. * s, w, note, 19. * s, REG, SILVER)
                        .text_align(TextAlign::Center),
                );
        }
        if progress > 0. {
            let [x, y, width, height] = frame.tile(a.cursor);
            let lerp = |from: f32, to: f32| from + (to - from) * progress;
            let width = lerp(width, w);
            let height = lerp(height, l.h - 146. * s);
            // Hold the previous photo through a page request as well as a decode.
            for ((p, index), offset, alpha) in a.slide.frames() {
                let [dx, dy, fw, fh] = shot_frame(width, height, offset);
                view = view.child(
                    rect(lerp(x, l.pad) + dx, lerp(y, 74. * s) + dy, fw, fh)
                        .child(image(self.demo, p, *index, fw, fh, 13. * s, s, true))
                        .opacity((progress * 5.).min(1.) * alpha),
                );
            }
        }
        let mut meta = row().gap(px(17. * s));
        if full && a.waiting {
            meta = meta.child(font("Загрузка…", 17. * s, MED, SILVER));
        } else if let Some(photo) = item {
            meta = meta
                .child(source(photo.is_local(), s))
                .child(div().w(px(1.)).h(px(19. * s)).bg(rgba(0xffffff47)))
                .child(font(photo.date.clone(), 17. * s, MED, SILVER))
                .child(font(
                    library::downloads::bytes(photo.bytes).replace('.', ","),
                    17. * s,
                    REG,
                    SILVER,
                ));
        }
        let mut buttons = row().gap(px(32. * s));
        if !full && !matches!(&gallery.state, State::Loading(_)) {
            buttons = buttons.child(action(
                a,
                Pad::X,
                hint_node(Pad::X, "Обновить", hints, s, false),
                cx,
            ));
        }
        if item.is_some() && !full {
            buttons = buttons.child(action(
                a,
                Pad::A,
                hint_node(Pad::A, "Открыть", hints, s, true),
                cx,
            ));
        }
        buttons = buttons.child(action(
            a,
            Pad::B,
            hint_node(
                Pad::B,
                if full {
                    "К снимкам"
                } else {
                    "Назад"
                },
                hints,
                s,
                false,
            ),
            cx,
        ));
        view.child(
            rect(l.pad, l.h - 69. * s, w, 52. * s)
                .flex()
                .items_center()
                .justify_between()
                .child(meta)
                .child(buttons),
        )
    }
}
