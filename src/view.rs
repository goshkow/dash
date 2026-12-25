use super::*;
mod browse;
mod layout;
pub(crate) use browse::ShopIndex;
mod context;
mod hub;
mod motion;
#[cfg(test)]
pub(crate) use motion::banner_height;
pub(crate) mod scroll;
mod shelves;
mod social;
mod space;
use art::{picture, Kind::*};
use gpui::{Div, Stateful};
mod details;
pub(crate) mod home;
mod pages;
mod popup;

pub const BG: u32 = 0x181818;
const SIDE: u32 = 0x1c1c1c;
const PANEL: u32 = 0x222222;
const HOVER: u32 = 0x303030;
const EDGE: u32 = 0x353535;
pub const WHITE: u32 = 0xf6f6f6;
const SOFT: u32 = 0xcccccc;
const MUTED: u32 = 0xa6a6a6;
const BRIGHT: u32 = 0xeeeeee;
const GREEN: u32 = 0xa2da8a;
const ACCENT: u32 = 0x999999;
const BOLD: FontWeight = FontWeight::BOLD;
const MED: FontWeight = FontWeight::SEMIBOLD;
const REG: FontWeight = FontWeight::NORMAL;
type Button = Stateful<Div>;

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Div {
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w.max(0.)))
        .h(px(h.max(0.)))
}
fn row() -> Div {
    div().flex().flex_row().items_center()
}
fn panel(x: f32, y: f32, w: f32, h: f32, r: f32) -> Div {
    rect(x, y, w, h)
        .rounded(px(r))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(0x303030))
}
// Normalise punctuation only for display. Keep store queries, IDs and paths intact.
fn display_text(s: impl Into<SharedString>) -> SharedString {
    let s = s.into();
    let dash = |c: char| {
        matches!(
            c,
            '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{fe58}' | '\u{fe63}' | '\u{ff0d}'
        )
    };
    if !s.is_ascii() && s.contains(dash) {
        s.replace(dash, "-").into()
    } else {
        s
    }
}
#[cfg(test)]
#[::core::prelude::v1::test]
fn normalizes_display_dashes_only() {
    assert_eq!(
        display_text("A\u{2014}B\u{2011}C 1\u{2013}3 \u{2212}25%").as_ref(),
        "A-B-C 1-3 -25%"
    );
}
fn font(s: impl Into<SharedString>, size: f32, weight: FontWeight, col: u32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px((size * 1.35).ceil()))
        .font_weight(weight)
        .text_color(rgb(col))
        .whitespace_nowrap()
        .child(display_text(s))
}
fn label(
    x: f32,
    mid: f32,
    width: f32,
    s: impl Into<SharedString>,
    size: f32,
    weight: FontWeight,
    c: u32,
) -> Div {
    let h = (size * 1.35).ceil();
    font(s, size, weight, c)
        .absolute()
        .top(px((mid - h / 2.).round()))
        .left(px(x))
        .w(px(width.max(0.)))
        .truncate()
}
fn icon(name: &str, size: f32, col: u32) -> Svg {
    svg()
        .path(format!("icons/{name}.svg"))
        .size(px(size))
        .flex_none()
        .text_color(rgb(col))
}
fn glyph(x: f32, mid: f32, name: &str, s: f32, c: u32) -> Div {
    rect(x, mid - s / 2., s, s).child(icon(name, s, c))
}
fn click(id: impl Into<SharedString>, d: Div, a: A, cx: &mut Cx) -> Button {
    // A hard dim on mouse-down flashes back to full brightness on the first frame.
    let pressed = if matches!(a, A::Ui(Cmd::Open(..)) | A::Back) {
        0.97
    } else {
        0.72
    };
    let anchor = std::rc::Rc::new(std::cell::Cell::new(None::<[f32; 4]>));
    let d = if matches!(a, A::Ui(Cmd::Product(_))) {
        let target = anchor.clone();
        d.child(
            canvas(
                |_, _, _| {},
                move |b, _, _, _| {
                    target.set(Some([
                        b.origin.x.into(),
                        b.origin.y.into(),
                        b.size.width.into(),
                        b.size.height.into(),
                    ]))
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    } else {
        d
    };
    d.id(ElementId::Name(id.into()))
        .cursor_pointer()
        .active(move |el| el.opacity(pressed))
        .on_click(cx.listener(move |me, _, _, cx| {
            cx.stop_propagation();
            let [side, top] = me.studio.inset;
            me.studio.origin = anchor
                .get()
                .map(|[x, y, w, h]| [x - side - me.studio.pad, y - top, w, h]);
            me.act(a, cx);
            me.studio.origin = None;
        }))
}
fn btn(
    id: impl Into<SharedString>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    title: &str,
    symbol: &str,
    a: A,
    cx: &mut Cx,
) -> Button {
    click(
        id,
        rect(x, y, w, h)
            .rounded(px(10.))
            .bg(rgb(0x313131))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .when(!symbol.is_empty(), |el| el.child(icon(symbol, 18., WHITE)))
            .when(!title.is_empty(), |el| {
                el.child(font(title.to_owned(), 14., MED, WHITE))
            }),
        a,
        cx,
    )
    .hover(|el| el.bg(rgb(0x414141)))
}
fn chip(
    id: impl Into<SharedString>,
    x: f32,
    y: f32,
    w: f32,
    title: &str,
    active: bool,
    a: A,
    cx: &mut Cx,
) -> Button {
    let color = if active { WHITE } else { SOFT };
    click(
        id,
        rect(x, y, w, 37.)
            .rounded(px(10.))
            .bg(rgb(if active { 0x444444 } else { 0x282828 }))
            .flex()
            .items_center()
            .justify_center()
            .child(font(title.to_owned(), 14., MED, color)),
        a,
        cx,
    )
    .hover(|s| s.bg(rgb(if active { 0x505050 } else { 0x3a3a3a })))
}
fn round(
    id: impl Into<SharedString>,
    x: f32,
    y: f32,
    d: f32,
    name: &str,
    a: A,
    cx: &mut Cx,
) -> Button {
    click(
        id,
        rect(x, y, d, d)
            .rounded_full()
            .bg(rgba(0xffffff1c))
            .border_1()
            .border_color(rgba(0xffffff23))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(
                name,
                d * 0.49,
                if name == "heart_on" { 0xff858e } else { WHITE },
            )),
        a,
        cx,
    )
    .hover(|el| el.bg(rgba(0xffffff38)))
}
impl Launcher {
    fn contact_status(&self, i: usize) -> (String, u32) {
        let f = &self.rt.contacts[i];
        if self.blocked(f.app, &f.game) {
            return (f.availability.label().into(), MUTED);
        }
        let (body, color) = if f.playing() {
            (format!("В игре · {}", self.contact_title(i)), GREEN)
        } else {
            (
                f.availability.label().into(),
                match f.availability {
                    Availability::Busy => 0xef9789,
                    Availability::Away | Availability::Snooze => 0xe9c690,
                    a if a.online() => GREEN,
                    _ => MUTED,
                },
            )
        };
        (
            if f.detail.is_empty() {
                body
            } else {
                format!("{body}  ·  {}", f.detail)
            },
            color,
        )
    }

    fn avatar(&self, i: usize, size: f32, online: bool) -> Div {
        let f = &self.rt.contacts[i];
        let photo = self.rt.contact_avatar(f);
        div()
            .relative()
            .flex_none()
            .size(px(size))
            .rounded_full()
            .bg(rgb(0x313131))
            .flex()
            .items_center()
            .justify_center()
            .when(self.demo, |d| {
                d.child(picture(FRIENDS[i].avatar, Face, size, size, size / 2.))
            })
            .when(!self.demo && !photo.is_empty(), |d| {
                d.child(art::framed(
                    img(std::path::PathBuf::from(photo)),
                    size,
                    size,
                    size * 0.5,
                ))
            })
            .when(!self.demo && photo.is_empty(), |d| {
                d.child(font(
                    f.name
                        .chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string(),
                    size * 0.42,
                    BOLD,
                    WHITE,
                ))
            })
            .when(online && f.availability.online(), |d| {
                d.child(
                    rect(size - 10., size - 10., 12., 12.)
                        .bg(rgb(match f.availability {
                            Availability::Busy => 0xef9789,
                            Availability::Away | Availability::Snooze => 0xe9c690,
                            _ => GREEN,
                        }))
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(SIDE)),
                )
            })
    }
    fn stack(&self, people: &[usize], s: f32) -> Div {
        let people = &people[..people.len().min(3)];
        let mut group = div()
            .relative()
            .w(px(s + (people.len().saturating_sub(1) as f32) * s * 0.72))
            .h(px(s));
        for (n, &id) in people.iter().enumerate() {
            group = group.child(
                rect(n as f32 * s * 0.72, 0., s, s)
                    .rounded_full()
                    .bg(rgb(BG))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.avatar(id, s - 4., false)),
            );
        }
        group
    }
}
fn fade(w: f32, h: f32, angle: f32, a: u32, b: u32, end: f32) -> Div {
    rect(0., 0., w, h).bg(linear_gradient(
        angle,
        linear_color_stop(rgba(a), 0.),
        linear_color_stop(rgba(b), end),
    ))
}
fn backdrop(g: &Game, w: f32, h: f32, r: f32, blur: f32) -> Div {
    let mut frame = rect(0., 0., w, h)
        .rounded(px(r))
        .overflow_hidden()
        .bg(rgb(g.color));
    if g.key != "custom" {
        // Keep portraits above the fold in a wide viewport.
        let ratio = if g.key == "aw2" { 1.94 } else { 3.097 };
        let image_h = h.max(w / ratio);
        let top = if matches!(g.key, "arc" | "rdr2" | "kcd" | "cs2" | "alan-wake") {
            0.
        } else {
            (h - image_h) / 2.
        };
        frame = frame.child(picture(g.key, Hero, w, image_h, 0.).absolute().top(px(top)));
        if blur > 0.001 {
            frame = frame.child(
                picture(g.key, Soft, w, image_h, 0.)
                    .absolute()
                    .top(px(top))
                    .opacity(blur),
            );
        }
    }
    let shade = if matches!(g.key, "cyberpunk" | "witcher" | "tsushima") {
        0x11111178
    } else {
        0x111111db
    };
    let frame = frame
        .child(fade(w, h, 90., shade, 0x11111100, 0.6))
        .child(fade(w, h, 0., 0x0b0b0b7a, 0x0b0b0b00, 0.41));
    rounded_edges(frame, w, h, r)
}

fn rounded_edges(mut frame: Div, w: f32, h: f32, r: f32) -> Div {
    if r > 0. {
        for (corner, x, y) in [
            ("tl", 0., 0.),
            ("tr", w - r, 0.),
            ("br", w - r, h - r),
            ("bl", 0., h - r),
        ] {
            frame = frame.child(rect(x, y, r, r).child(icon(corner, r, BG)));
        }
    }
    frame
}
// Epic's landscape thumbnails already include the title. A game launched
// through Epic can still use an unlettered Steam or bundled background.
fn thumbnail_has_title(g: &Game) -> bool {
    g.key.starts_with("epic-") || (g.store == Store::Epic && g.key.starts_with("store-"))
}

fn logo(g: &Game, x: f32, y: f32, w: f32, h: f32) -> Div {
    logo_layer(g, x, y, w, h, Logo)
}
fn fit_logo(w: f32, h: f32, ratio: f32) -> (f32, f32) {
    let ratio = if ratio.is_finite() && ratio > 0. {
        ratio
    } else {
        1.
    };
    ((h * ratio).min(w), (w / ratio).min(h))
}
fn logo_layer(g: &Game, x: f32, y: f32, w: f32, h: f32, kind: art::Kind) -> Div {
    let ratio = art::logo_ratio(g.key);
    let font_size = (h * 0.55)
        .min(34.)
        .min(w / (0.63 * g.title.chars().count().max(1) as f32))
        .max(10.);
    if !art::has_logo(g.key) {
        return label(x, y + h / 2., w, g.title.clone(), font_size, BOLD, WHITE);
    }
    let (width, height) = ratio.map(|r| fit_logo(w, h, r)).unwrap_or((w, h));
    let title = g.title.clone();
    rect(x, y, w, h).overflow_hidden().child(
        picture(g.key, kind, width, height, 0.)
            .with_fallback(move || {
                label(0., height * 0.5, w, title.clone(), font_size, BOLD, WHITE).into_any_element()
            })
            .absolute()
            .left(px(0.))
            .top(px((h - height) * 0.5))
            .max_w(px(w))
            .max_h(px(h))
            .flex_none(),
    )
}
const COVER_RADIUS: f32 = 12.;
const COVER_LINE: u32 = 0xffffff20;

fn cover_outline(w: f32, h: f32, radius: f32) -> Div {
    rect(0., 0., w, h)
        .rounded(px(radius))
        .border_1()
        .border_color(rgba(COVER_LINE))
}

fn cover_image(key: &'static str, title: String, w: f32, h: f32, r: f32) -> gpui::Img {
    // A real fallback cannot bleed through the poster on fades or hover.
    let fallback = move || {
        label(9., h / 2., w - 18., title.clone(), 14., MED, SOFT)
            .text_align(TextAlign::Center)
            .into_any_element()
    };
    picture(key, Cover, w, h, r)
        .with_loading(fallback.clone())
        .with_fallback(fallback)
        .absolute()
        .top_0()
        .left_0()
}
fn poster(g: &Game, w: f32, h: f32, r: f32) -> Div {
    let d = div()
        .w(px(w))
        .h(px(h))
        .rounded(px(r))
        .bg(rgb(PANEL))
        .relative()
        .overflow_hidden();
    let poster = if g.key == "custom" {
        d.bg(linear_gradient(
            140.,
            linear_color_stop(rgb(g.color), 0.),
            linear_color_stop(rgb(0x222222), 1.),
        ))
        .flex()
        .flex_col()
        .justify_center()
        .items_center()
        .gap(px(12.))
        .child(icon("game", w * 0.33, SOFT))
        .child(
            font(g.title.clone(), 16., BOLD, WHITE)
                .max_w(px(w - 10.))
                .truncate(),
        )
    } else {
        d.child(cover_image(g.key, g.title.clone(), w, h, r))
    };
    poster.child(cover_outline(w, h, r))
}

// GPUI uses logical pixels. Only the layout geometry changes with page density.
pub(crate) fn sidebar_width(viewport: f32) -> f32 {
    (viewport * 0.139).round().clamp(198., 238.)
}
pub(crate) fn page_padding(width: f32) -> f32 {
    (width * 0.029).round().clamp(20., 52.)
}
pub(crate) fn navigation(height: f32) -> (f32, f32) {
    if height < 750. {
        (66., 40.)
    } else {
        (80., (height * 0.053).round().clamp(43., 49.))
    }
}

// These are window dimensions, independent of the sidebar and page layout.
pub(crate) const TOP_NAV: f32 = 54.;
const CAPTION_WIDTH: f32 = 44.;
const CAPTION_HEIGHT: f32 = 30.;
const WINDOW_CONTROLS: f32 = 3. * CAPTION_WIDTH;
fn caption_rect(width: f32, i: usize) -> [f32; 4] {
    [
        width - WINDOW_CONTROLS + i as f32 * CAPTION_WIDTH,
        0.,
        CAPTION_WIDTH,
        CAPTION_HEIGHT,
    ]
}
// Keep the full Windows caption targets, but exclude the docked game controls from dragging.
fn drag_spans(w: f32, side: f32, h: f32, scroll: Option<f32>) -> Vec<[f32; 4]> {
    let end = w - WINDOW_CONTROLS;
    let Some(offset) = scroll else {
        return vec![[0., 0., end, CAPTION_HEIGHT]];
    };
    let full = w - side;
    let pad = page_padding(full);
    let inner = full - pad * 2.;
    let head = details::game_header(inner, motion::banner_height(full, h), offset);
    let wide = inner >= 970.;
    let (play, diameter) = if wide { (150., 49.) } else { (132., 43.) };
    let center = head.bar_y - offset + head.bar_h * 0.5;
    let x = side + pad + 20. + 177. * head.dock;
    let mut zones = vec![];
    if head.dock > 0.76 {
        zones.push((side + pad - 4., 34., center - 17.));
    }
    zones.extend([
        (x, play, center - diameter * 0.5),
        (x + play + 12., diameter, center - diameter * 0.5),
        (x + play + diameter + 23., diameter, center - diameter * 0.5),
    ]);
    let mut spans = Vec::new();
    let mut cursor = 0.;
    for (x, width, top) in zones {
        if top >= CAPTION_HEIGHT || x >= end {
            continue;
        }
        if x > cursor {
            spans.push([cursor, 0., x - cursor, CAPTION_HEIGHT]);
        }
        spans.push([x, 0., width.min(end - x), (top - 1.).max(0.)]);
        cursor = (x + width).min(end);
    }
    if end > cursor {
        spans.push([cursor, 0., end - cursor, CAPTION_HEIGHT]);
    }
    spans
}

impl Launcher {
    pub fn chrome(&self, w: f32, h: f32, side: f32) -> Div {
        let docked = matches!(self.page, P::Game(_))
            && details::dock_overlaps_caption(w - side, h, self.scroll);
        let upper = self.rt.prefs.top_nav;
        let mut bar = rect(0., 0., w, if upper { TOP_NAV } else { CAPTION_HEIGHT });
        let spans = if upper {
            vec![]
        } else {
            drag_spans(w, side, h, docked.then_some(self.scroll))
        };
        for [x, _, width, height] in spans {
            if width > 0. {
                bar = bar
                    .child(rect(x, 0., width, height).window_control_area(WindowControlArea::Drag));
            }
        }
        for (i, (name, area)) in [
            ("min", WindowControlArea::Min),
            ("max", WindowControlArea::Max),
            ("x", WindowControlArea::Close),
        ]
        .into_iter()
        .enumerate()
        {
            let [left, top, width, height] = caption_rect(w, i);
            let height = if upper { TOP_NAV } else { height };
            let close = matches!(area, WindowControlArea::Close);
            bar = bar.child(
                rect(left, top, width, height)
                    .id(("window", i))
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .window_control_area(area)
                    // GPUI dispatches caption mouse events to the UI before Windows handles
                    // them. Consume the close click here, including when a page is under it.
                    .when(close, |control| {
                        control.on_click(|_, window, cx| {
                            cx.stop_propagation();
                            window.remove_window();
                        })
                    })
                    .hover(move |e| e.bg(rgb(if close { 0xd83642 } else { 0x373737 })))
                    .child(icon(name, 16., SOFT)),
            );
        }
        bar
    }

    // The title bars own their search field. Ctrl+K focuses the same control.
    fn search_field(&self, x: f32, y: f32, width: f32, cx: &mut Cx) -> Div {
        let shop = self.page == P::Shop;
        let q = if shop { &self.store_query } else { &self.query };
        let filled = !q.is_empty();
        let hint = if shop && width >= 308. {
            "Поиск в Steam и Epic Games"
        } else if !shop && width >= 265. {
            "Поиск в библиотеке"
        } else {
            "Поиск"
        };
        let shortcut = !filled && !self.editing && width >= 158.;
        let keep = ((width - if filled { 78. } else { 52. }) / 9.).max(5.) as usize;
        let value = if filled || self.editing {
            let from = q.chars().count().saturating_sub(keep);
            format!(
                "{}{}{}",
                if from > 0 { "…" } else { "" },
                q.chars().skip(from).collect::<String>(),
                if self.editing { "│" } else { "" }
            )
        } else {
            hint.to_owned()
        };
        let field = rect(0., 0., width, 40.)
            .rounded(px(11.))
            .bg(rgba(0x212121ed))
            .border_1()
            .border_color(if self.editing {
                rgb(ACCENT)
            } else {
                rgba(0xffffff21)
            })
            .child(glyph(13., 19., "search", 18., SOFT))
            .child(label(
                40.,
                19.,
                width
                    - if shortcut {
                        105.
                    } else if filled {
                        76.
                    } else {
                        49.
                    },
                value,
                14.,
                REG,
                if filled || self.editing { WHITE } else { SOFT },
            ))
            .when(shortcut, |e| {
                e.child(label(width - 55., 19., 48., "Ctrl K", 12., MED, MUTED))
            });
        rect(x, y, width, 40.)
            .child(click("search", field, A::Search, cx).hover(|s| s.bg(rgb(0x323232))))
            .when(filled, |d| {
                d.child(
                    click(
                        "clear-search",
                        rect(width - 37., 4., 32., 32.)
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("x", 16., SOFT)),
                        A::Clear,
                        cx,
                    )
                    .hover(|el| el.bg(rgb(HOVER))),
                )
            })
    }
    pub fn sidebar(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let pad = (w * 0.06).round();
        let inner = w - 2. * pad;
        let tight = h < 750.;
        let (nav_y, step) = navigation(h);
        let mut d = self
            .side_back(w, h)
            .border_r_1()
            .border_color(rgb(0x2f2f2f))
            .child(
                svg()
                    .path("dash-srez.svg")
                    .absolute()
                    .left(px(pad + 10.))
                    .top(px(if tight { 17. } else { 26. }))
                    .w(px(36. * 164. / 40.))
                    .h(px(36.))
                    .text_color(rgb(WHITE)),
            );
        let entries = [
            (P::Home, "home", "Главная"),
            (P::Games, "library", "Библиотека"),
            (P::Shop, "bag", "Магазин"),
            (P::Friends, "people", "Друзья"),
            (P::Storage, "disk", "Хранилище"),
        ];
        for (i, (page, _symbol, name)) in entries.into_iter().enumerate() {
            let active = self.page == page
                || (matches!(self.page, P::Sale(_)) && page == P::Shop)
                || (matches!(self.page, P::Game(_) | P::Downloads) && page == P::Games);
            let col = if active { WHITE } else { SOFT };
            let mut item = rect(pad, nav_y + step * i as f32, inner, step - 4.)
                .rounded(px(11.))
                .child(rect(14., (step - 4.) / 2. - 10., 20., 20.).child(self.nav_symbol(i, 20.)))
                .child(label(
                    48.,
                    (step - 4.) / 2.,
                    inner - 66.,
                    name,
                    15.5,
                    MED,
                    col,
                ));
            item = item.bg(rgba(
                0xffffff00 | (motion::smooth(self.studio.nav[i]) * 30.) as u32,
            ));
            if page == P::Friends && (self.rt.live || self.rt.epic_live) {
                item = item.child(
                    rect(inner - 35., (step - 25.) / 2., 22., 21.)
                        .bg(rgb(0x393939))
                        .rounded(px(7.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(font(
                            self.rt
                                .contacts
                                .iter()
                                .filter(|f| f.availability.online())
                                .count()
                                .to_string(),
                            12.,
                            BOLD,
                            WHITE,
                        )),
                );
            }
            d = d.child(
                click(format!("nav{i}"), item, A::Go(page), cx)
                    .hover(move |s| s.bg(rgb(if active { 0x424242 } else { 0x282828 }))),
            );
        }
        let section = nav_y + 5. * step + 17.;
        let transfer = self
            .rt
            .transfers
            .iter()
            .find(|t| t.phase != library::downloads::Phase::Update && self.show_download(t));
        let mut bottom = h - 98.;
        if let Some(status) = self.rt.updater.badge() {
            bottom -= 50.;
            let tile = rect(pad, bottom, inner, 42.)
                .rounded(px(11.))
                .bg(rgba(0x74bcff20))
                .child(glyph(14., 21., "download", 16., 0x74bcff))
                .child(label(40., 21., inner - 46., status, 13., MED, WHITE));
            d = d.child(
                click("side-update", tile, A::Go(P::Downloads), cx).hover(|s| s.bg(rgb(HOVER))),
            );
        }
        if transfer.is_some() {
            bottom -= 72.;
        }
        if let Some(t) = transfer {
            let i = self.download_game(t);
            let name = i.map_or_else(|| t.title.clone(), |i| self.games[i].title.clone());
            let mut tile = rect(pad, bottom, inner, 62.)
                .rounded(px(11.))
                .bg(rgb(PANEL));
            if let Some(g) = i.map(|i| &self.games[i]).filter(|g| g.key != "custom") {
                tile =
                    tile.child(rect(9., 8., 30., 45.).child(picture(g.key, Cover, 30., 45., 5.)));
            } else {
                tile = tile.child(glyph(14., 30., t.target.store().icon(), 20., SOFT));
            }
            let progress = t.progress().filter(|_| t.done > 0);
            let note = progress.map_or_else(
                || t.phase.label().to_string(),
                |v| format!("{:.1}%  ·  {}", 100. * v, t.phase.label()),
            );
            tile = tile
                .child(label(48., 17., inner - 54., name, 14., BOLD, WHITE))
                .child(label(48., 35., inner - 54., note, 12., MED, SOFT))
                .child(
                    rect(48., 49., inner - 60., 3.)
                        .rounded_full()
                        .bg(rgb(EDGE))
                        .child(
                            rect(0., 0., (inner - 60.) * progress.unwrap_or(0.), 3.)
                                .rounded_full()
                                .bg(rgb(GREEN)),
                        ),
                );
            d = d.child(
                click("sidebar-download", tile, A::Go(P::Downloads), cx)
                    .hover(|e| e.bg(rgb(HOVER))),
            );
        }
        let visible = (((bottom - section - 62.) / 55.).floor() as usize).min(4);
        if visible > 0
            && self
                .rt
                .contacts
                .iter()
                .any(|f| f.playing() && !self.blocked(f.app, &f.game))
        {
            d = d
                .child(rect(pad + 9., section, inner - 18., 1.).bg(rgb(EDGE)))
                .child(click(
                    "online",
                    rect(pad + 11., section + 16., inner - 22., 29.)
                        .child(label(
                            0.,
                            14.,
                            inner - 50.,
                            "СЕЙЧАС ИГРАЮТ",
                            11.5,
                            BOLD,
                            MUTED,
                        ))
                        .child(glyph(inner - 39., 14., "right", 16., MUTED)),
                    A::Go(P::Friends),
                    cx,
                ));
            for (position, (i, f)) in self
                .rt
                .contacts
                .iter()
                .enumerate()
                .filter(|(_, f)| f.playing() && !self.blocked(f.app, &f.game))
                .take(visible)
                .enumerate()
            {
                d = d.child(
                    click(
                        format!("friend{i}"),
                        rect(pad, section + 51. + position as f32 * 55., inner, 52.)
                            .rounded(px(10.))
                            .child(rect(10., 8., 36., 36.).child(self.avatar(i, 36., true)))
                            .child(label(
                                58.,
                                16.,
                                inner - 85.,
                                f.name.clone(),
                                14.5,
                                MED,
                                WHITE,
                            ))
                            .child(label(
                                58.,
                                35.,
                                inner - 60.,
                                self.contact_title(i),
                                12.5,
                                REG,
                                MUTED,
                            ))
                            .child(glyph(inner - 25., 18., f.store.icon(), 15., MUTED)),
                        A::Show(D::Friend(i)),
                        cx,
                    )
                    .hover(|e| e.bg(rgb(HOVER))),
                );
            }
        }
        let photo = rect(7., 9., 41., 41.)
            .rounded_full()
            .bg(rgb(HOVER))
            .flex()
            .items_center()
            .justify_center();
        let photo = if let Some(path) = self.rt.avatar.as_ref() {
            photo.child(art::framed(img(path.clone()), 41., 41., 20.5))
        } else if self.demo {
            photo.child(img("cat.svg").size(px(41.)).rounded_full())
        } else if self.rt.user != 0 {
            photo.child(icon("steam", 26., WHITE))
        } else {
            photo.child(font(
                self.name()
                    .chars()
                    .next()
                    .unwrap_or('П')
                    .to_uppercase()
                    .to_string(),
                17.,
                MED,
                WHITE,
            ))
        };
        let account = rect(pad, h - 75., inner - 38., 60.)
            .rounded(px(11.))
            .child(photo)
            .child(
                rect(38., 39., 12., 12.)
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(SIDE))
                    .bg(rgb(
                        if self.demo
                            || self.rt.steam_game != 0
                            || self.rt.playing.len() > self.rt.starting.len()
                            || self.rt.live
                            || self.rt.epic_live
                        {
                            GREEN
                        } else {
                            MUTED
                        },
                    )),
            )
            .child(label(
                54.,
                19.,
                inner - 92.,
                if !self.demo && self.rt.name.is_empty() {
                    "Профиль".into()
                } else {
                    self.name()
                },
                16.,
                MED,
                WHITE,
            ))
            .when(self.rt.user != 0, |row| {
                row.child(glyph(54., 40., "steam", 14., SOFT)).child(label(
                    73.,
                    40.,
                    inner - 111.,
                    "Steam",
                    12.5,
                    MED,
                    SOFT,
                ))
            })
            .when(self.rt.user == 0, |row| {
                row.child(label(
                    54.,
                    40.,
                    inner - 92.,
                    if self.demo {
                        "В сети"
                    } else {
                        "Подключения"
                    },
                    12.5,
                    REG,
                    MUTED,
                ))
            });
        d.child(rect(pad + 4., h - 89., inner - 8., 1.).bg(rgb(EDGE)))
            .child(click("profile", account, A::Go(P::Showcase), cx).hover(|e| e.bg(rgb(HOVER))))
            .child(
                click(
                    "settings",
                    rect(w - pad - 36., h - 63., 36., 36.)
                        .rounded(px(9.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("gear", 21., MUTED)),
                    A::Show(D::Settings),
                    cx,
                )
                .hover(|e| e.bg(rgb(HOVER))),
            )
    }
    pub(super) fn loading_rows(&self, x: f32, y: f32, w: f32, n: usize) -> Div {
        let phase = if self.motion {
            (self.start.elapsed().as_secs_f32() * 4.).sin()
        } else {
            0.
        };
        let tone = rgba(0xffffff00 | (22. + phase * 7.) as u32);
        let mut group = rect(x, y, w, n as f32 * 84.);
        for row in 0..n {
            group = group.child(
                rect(0., row as f32 * 84., w, 74.)
                    .rounded(px(13.))
                    .bg(rgba(0xffffff08))
                    .child(rect(11., 11., 91., 52.).rounded(px(8.)).bg(tone))
                    .child(
                        rect(118., 19., (w - 140.) * 0.79, 13.)
                            .rounded(px(6.))
                            .bg(tone),
                    )
                    .child(
                        rect(118., 44., (w - 140.) * 0.48, 10.)
                            .rounded(px(5.))
                            .bg(tone),
                    ),
            );
        }
        group
    }
    pub fn body(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let pad = self.studio.pad;
        let inner = w - pad * 2.;
        let (page, full) = match self.page {
            P::Home => self.home(inner, h, cx),
            P::Shop => self.browse(inner, h, cx),
            P::Sale(store) => self.sale_page(store, inner, h, cx),
            P::Game(i) => self.details(i, inner, h, cx),
            P::Downloads => self.downloads(inner, h, cx),
            P::Showcase => self.showcase(inner, h, cx),
            _ => self.other(inner, h, cx),
        };
        (rect(pad, -self.scroll, inner, full).child(page), full)
    }
}

#[cfg(test)]
mod layout_tests {
    use super::{caption_rect, navigation, page_padding, sidebar_width};
    #[test]
    fn epic_thumbnails_use_the_artwork_source_and_keep_the_detail_logo() {
        use super::{art, thumbnail_has_title, Store};
        let mut game = crate::fixtures::library().remove(0);
        game.store = Store::Epic;
        game.key = art::remote(
            "epic-thumbnail-test".into(),
            ["".into(), "landscape.jpg".into(), "logo.png".into()],
        );
        assert!(thumbnail_has_title(&game));
        assert!(art::has_logo(game.key));
        for key in ["epic-deal-test", "epic-free-test", "store-test"] {
            game.key = key;
            assert!(thumbnail_has_title(&game));
        }
        for key in ["steam-123", "arc", "custom"] {
            game.key = key;
            assert!(!thumbnail_has_title(&game));
        }
    }

    #[test]
    fn original_window_controls_stay_at_the_right_edge() {
        for width in [920., 1280., 1724., 1920., 2560.] {
            assert_eq!(caption_rect(width, 0), [width - 132., 0., 44., 30.]);
            assert_eq!(caption_rect(width, 1), [width - 88., 0., 44., 30.]);
            assert_eq!(caption_rect(width, 2), [width - 44., 0., 44., 30.]);
        }
    }

    #[test]
    fn docked_actions_are_clear_of_the_window_drag_region() {
        for w in [920., 1280., 1724., 1920., 2560.] {
            let side = sidebar_width(w);
            let start = side + page_padding(w - side);
            let spans = super::drag_spans(w, side, 860., 640_f32.into());
            let draggable = |x: f32, y: f32| {
                spans
                    .iter()
                    .any(|&[left, _, width, height]| x >= left && x < left + width && y < height)
            };
            let wide = w - side - 2. * super::page_padding(w - side) >= 970.;
            let play = if wide { 150. } else { 132. };
            for x in [start + 13., start + 207., start + 197. + play + 18.] {
                assert!(!draggable(x, 25.));
                assert!(draggable(x, 5.));
            }
            assert!(draggable(start + 98., 25.));
            assert!(!draggable(w - 90., 5.));
        }
    }
    #[test]
    fn tall_and_wide_logos_never_cover_controls() {
        for ratio in [0.12, 0.84, 1., 2.85, 7., 12., f32::NAN] {
            let (w, h) = super::fit_logo(420., 95., ratio);
            assert!(w <= 420. && h <= 95. && w > 0. && h > 0.);
        }
    }
    #[test]
    fn compact_layout_without_scaling_controls() {
        for width in [920., 960., 1280., 1366., 1440., 1680., 1920., 2560.] {
            let menu = sidebar_width(width);
            let original = (width * 0.148).clamp(210., 254.);
            assert!((0.93..=0.95).contains(&(menu / original)));
            let page = width - menu;
            assert!(page - 2. * page_padding(page) >= 680.);
        }
        for height in [600., 720., 749., 750., 1080.] {
            let (nav, step) = navigation(height);
            assert!(nav >= 66. && nav <= 80.);
            assert!(nav + step * 5. <= height - 98.);
        }
    }
}
