use super::*;
pub(crate) mod browse;
mod cart;
mod couch;
pub(crate) use couch::pad_cap;
mod layout;
mod local_art;
use local_art::{local_art_fallback, local_background, local_game_icon, local_mark};
pub(crate) mod login;
pub(crate) mod login_fields;
mod settings;
pub(crate) const SETTINGS_TABS: usize = settings::TAB_COUNT;
mod welcome;
pub(crate) use browse::ShopIndex;
mod context;
pub(crate) mod hub;
mod motion;
#[cfg(test)]
pub(crate) use motion::banner_height;
pub(crate) mod scroll;
mod shelves;
mod social;
mod workshop_search;
pub(crate) use social::{nav_unread, FriendSearch};
mod space;
use art::{picture, Kind::*};
use gpui::{Div, Stateful};
mod article;
mod awards;
pub(crate) use awards::{
    progress as award_progress, rarity as award_rarity, secret as award_secret,
    unlocked as award_unlocked,
};
mod agreements;
mod captures;
mod cloud;
mod community;
mod details;
mod extras;
pub(crate) mod home;
mod inventory;
mod pages;
mod players;
mod popup;
mod product_page;
pub(crate) use product_page::loading_tile;
pub(crate) use product_page::DescriptionLayout;
mod profile;
mod reader;
mod tray;
mod wish;

pub const BG: u32 = 0x181818;
pub(crate) const SIDE: u32 = 0x1c1c1c;
pub(crate) const PANEL: u32 = 0x222222;
pub(crate) const HOVER: u32 = 0x303030;
pub(crate) const EDGE: u32 = 0x353535;
pub const WHITE: u32 = 0xf6f6f6;
pub(crate) const SOFT: u32 = 0xcccccc;
pub(crate) const MUTED: u32 = 0xa6a6a6;
pub(crate) const BRIGHT: u32 = 0xeeeeee;
pub(crate) const GREEN: u32 = 0xa2da8a;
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
pub(crate) fn font(s: impl Into<SharedString>, size: f32, weight: FontWeight, col: u32) -> Div {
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
pub(crate) fn icon(name: &str, size: f32, col: u32) -> Svg {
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
    // GPUI carries a pending mouse-down across frames by element ID. A new
    // job or a different command in the same slot must require a fresh click.
    let id = id.into();
    let id = match a {
        A::Ui(Cmd::Transfer(key) | Cmd::AskCancel(key)) => {
            SharedString::from(format!("{id}-{}", key.identity()))
        }
        _ => id,
    };
    anchored_click(id, d, a, cx, None)
}

fn article_click(id: impl Into<SharedString>, d: Div, a: A, cx: &mut Cx, w: f32, h: f32) -> Button {
    anchored_click(id, d, a, cx, Some([0., 0., w, h]))
}

fn anchored_click(
    id: impl Into<SharedString>,
    d: Div,
    a: A,
    cx: &mut Cx,
    media: Option<[f32; 4]>,
) -> Button {
    bound_click(id, d, a, cx, media, move |_| Some(a))
}

fn bound_click(
    id: impl Into<SharedString>,
    d: Div,
    a: A,
    cx: &mut Cx,
    media: Option<[f32; 4]>,
    resolve: impl Fn(&Launcher) -> Option<A> + 'static,
) -> Button {
    // A hard dim on mouse-down flashes back to full brightness on the first frame.
    let pressed = if media.is_some() || matches!(a, A::Ui(Cmd::Open(..)) | A::Back) {
        0.97
    } else {
        0.72
    };
    // Measure the artwork relative to the painted button. Prices and captions
    // belong to the hit target, never to the moving image. Text-only links use
    // ordinary navigation instead of inventing a cover from their bounds.
    let anchor = media.map(|_| std::rc::Rc::new(std::cell::Cell::new(None::<[f32; 2]>)));
    let d = if let Some(target) = anchor.clone() {
        d.child(
            canvas(
                |_, _, _| {},
                move |b, _, _, _| target.set(Some([b.origin.x.into(), b.origin.y.into()])),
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
            let Some(a) = resolve(me) else {
                return;
            };
            let painted = anchor.as_ref().and_then(|pos| pos.get());
            me.studio.origin = painted.zip(media).map(|(position, art)| {
                // Articles fly in window coordinates. Product origins use
                // the source page's content column, including on Back.
                let [side, top] = me.studio.inset;
                let left = if matches!(a, A::Ui(Cmd::Product(_))) {
                    side + me.studio.pad
                } else if me.rt.prefs.top_nav {
                    0.
                } else {
                    side
                };
                motion::art_origin(position, art, [left, top])
            });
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
    pub(crate) fn contact_status(&self, i: usize) -> (String, u32) {
        let f = &self.rt.contacts[i];
        if self.blocked(f.app, &f.game) {
            return (f.availability.label().into(), MUTED);
        }
        let (body, color) = if f.playing() {
            let title = self.contact_title(i);
            if title.is_empty() {
                ("В игре".into(), GREEN)
            } else {
                (format!("В игре · {title}"), GREEN)
            }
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

    pub(crate) fn avatar(&self, i: usize, size: f32, online: bool) -> Div {
        let f = &self.rt.contacts[i];
        let photo = self.rt.contact_avatar(f);
        let fixture = FRIENDS.get(i).filter(|_| self.demo);
        div()
            .relative()
            .flex_none()
            .size(px(size))
            .rounded_full()
            .bg(rgb(0x313131))
            .flex()
            .items_center()
            .justify_center()
            .when_some(fixture, |d, friend| {
                d.child(picture(friend.avatar, Face, size, size, size / 2.))
            })
            .when(fixture.is_none() && !photo.is_empty(), |d| {
                d.child(art::framed(
                    img(std::path::PathBuf::from(photo)),
                    size,
                    size,
                    size * 0.5,
                ))
            })
            .when(fixture.is_none() && photo.is_empty(), |d| {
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
// A single game can be on both a store page and a personal shelf. Resolve
// each slot against that exact game, never by looking up its shared asset key.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArtSource {
    Original,
    Library,
}

impl ArtSource {
    fn from_store(store: bool) -> Self {
        if store {
            Self::Original
        } else {
            Self::Library
        }
    }

    fn cards(page: P) -> Self {
        Self::from_store(matches!(page, P::Shop | P::Wishlist | P::Sale(_)))
    }

    fn key(self, g: &Game, kind: art::Kind) -> &'static str {
        match self {
            Self::Original => g.key,
            Self::Library if local_art_fallback(g, kind) => "custom",
            Self::Library => g.library_art(kind),
        }
    }

    fn embedded_title(self, g: &Game) -> bool {
        thumbnail_has_title(g)
            && (self == Self::Original || !(g.custom_art(Small) || g.custom_art(Logo)))
    }
}

fn backdrop(g: &Game, w: f32, h: f32, r: f32, blur: f32) -> Div {
    backdrop_for(ArtSource::Original, g, w, h, r, blur)
}

fn library_backdrop(g: &Game, w: f32, h: f32, r: f32, blur: f32) -> Div {
    backdrop_for(ArtSource::Library, g, w, h, r, blur)
}

fn backdrop_for(source: ArtSource, g: &Game, w: f32, h: f32, r: f32, blur: f32) -> Div {
    let key = source.key(g, Hero);
    let mut frame = rect(0., 0., w, h)
        .rounded(px(r))
        .overflow_hidden()
        .bg(rgb(g.color));
    if source == ArtSource::Library && local_art_fallback(g, Hero) {
        frame = frame.child(local_background(g, w, h, r));
    } else if key != "custom" {
        // Keep portraits above the fold in a wide viewport.
        let ratio = if key == "aw2" { 1.94 } else { 3.097 };
        let image_h = if source == ArtSource::Library && g.custom_art(Hero) {
            h
        } else {
            h.max(w / ratio)
        };
        let top = if matches!(key, "arc" | "rdr2" | "kcd" | "cs2" | "alan-wake") {
            0.
        } else {
            (h - image_h) / 2.
        };
        frame = frame.child(picture(key, Hero, w, image_h, 0.).absolute().top(px(top)));
        if blur > 0.001 {
            frame = frame.child(
                picture(source.key(g, Soft), Soft, w, image_h, 0.)
                    .absolute()
                    .top(px(top))
                    .opacity(blur),
            );
        }
    }
    let shade = if matches!(key, "cyberpunk" | "witcher" | "tsushima") {
        0x11111178
    } else {
        0x111111db
    };
    let frame = frame
        .child(fade(w, h, 90., shade, 0x11111100, 0.6))
        .child(fade(w, h, 0., 0x0b0b0b7a, 0x0b0b0b00, 0.41));
    rounded_edges(frame, w, h, r)
}

pub(crate) fn rounded_edges(frame: Div, w: f32, h: f32, r: f32) -> Div {
    if r <= 0. {
        return frame;
    }
    // Clip a single border to the artwork. Its inner arc follows the frame
    // continuously at fractional DPI, without four separately snapped sprites.
    // The outer arc must enclose the frame's square corner at sqrt(2) * r.
    let bleed = (0.5 * r).ceil() + 1.;
    frame.overflow_hidden().child(
        rect(-bleed, -bleed, w + 2. * bleed, h + 2. * bleed)
            .rounded(px(r + bleed))
            .border(px(bleed))
            .border_color(rgb(BG)),
    )
}
// Epic's landscape thumbnails already include the title. A game launched
// through Epic can still use an unlettered Steam or bundled background.
fn thumbnail_has_title(g: &Game) -> bool {
    g.key.starts_with("epic-") || (g.store == Store::Epic && g.key.starts_with("store-"))
}

fn logo(g: &Game, x: f32, y: f32, w: f32, h: f32) -> Div {
    rect(x, y, w, h).child(game_logo_layer(ArtSource::Original, g, w, h, Logo, false))
}
fn library_logo(g: &Game, x: f32, y: f32, w: f32, h: f32) -> Div {
    rect(x, y, w, h).child(game_logo(g, w, h, false))
}
fn fit_logo(w: f32, h: f32, ratio: f32) -> (f32, f32) {
    let ratio = if ratio.is_finite() && ratio > 0. {
        ratio
    } else {
        1.
    };
    ((h * ratio).min(w), (w / ratio).min(h))
}
pub(crate) fn game_logo(g: &Game, w: f32, h: f32, centered: bool) -> Div {
    game_logo_layer(ArtSource::Library, g, w, h, Logo, centered)
}
fn game_logo_layer(
    source: ArtSource,
    g: &Game,
    w: f32,
    h: f32,
    kind: art::Kind,
    centered: bool,
) -> Div {
    if source == ArtSource::Library && local_art_fallback(g, kind) {
        return local_mark(g, w, h, centered);
    }
    let key = source.key(g, kind);
    let ratio = art::logo_ratio(key);
    let font_size = (h * 0.55)
        .min(34.)
        .min(w / (0.63 * g.title.chars().count().max(1) as f32))
        .max(10.);
    if !art::has_logo(key) {
        return label(0., h / 2., w, g.title.clone(), font_size, BOLD, WHITE)
            .when(centered, |d| d.text_align(TextAlign::Center));
    }
    let (width, height) = ratio.map(|r| fit_logo(w, h, r)).unwrap_or((w, h));
    let title = g.title.clone();
    let left = if centered { (w - width) * 0.5 } else { 0. };
    div().relative().w(px(w)).h(px(h)).overflow_hidden().child(
        picture(key, kind, width, height, 0.)
            .with_fallback(move || {
                label(0., height * 0.5, w, title.clone(), font_size, BOLD, WHITE)
                    .when(centered, |d| d.text_align(TextAlign::Center))
                    .into_any_element()
            })
            .absolute()
            .left(px(left))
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
    poster_for(ArtSource::Original, g, w, h, r)
}
fn library_poster(g: &Game, w: f32, h: f32, r: f32) -> Div {
    poster_for(ArtSource::Library, g, w, h, r)
}
fn poster_for(source: ArtSource, g: &Game, w: f32, h: f32, r: f32) -> Div {
    let key = source.key(g, Cover);
    let d = div()
        .w(px(w))
        .h(px(h))
        .rounded(px(r))
        .bg(rgb(PANEL))
        .relative()
        .overflow_hidden();
    let poster = if source == ArtSource::Library && local_art_fallback(g, Cover) {
        d.child(local_background(g, w, h, r))
            .child(rect(w * 0.065, h * 0.1, w * 0.87, h * 0.8)
                .child(local_mark(g, w * 0.87, h * 0.8, true)))
    } else if key == "custom" {
        let kind = AppIcon(g.steam);
        let mark = if source == ArtSource::Library && g.custom_art(kind) {
            let size = w * 0.33;
            picture(g.library_art(kind), kind, size, size, size * 0.2).into_any_element()
        } else {
            icon("game", w * 0.33, SOFT).into_any_element()
        };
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
        .child(mark)
        .child(
            font(g.title.clone(), 16., BOLD, WHITE)
                .max_w(px(w - 10.))
                .truncate(),
        )
    } else {
        d.child(cover_image(key, g.title.clone(), w, h, r))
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
// Store controls, product details and shelves share a reading column. The
// backdrop and the featured row still use the full content area.
pub(crate) fn store_padding(width: f32) -> f32 {
    let base = page_padding(width);
    (width / 16.)
        .round()
        .max((width - 1680.) * 0.5)
        .clamp(base, ((width - 700.) * 0.5).max(base))
}

impl Launcher {
    pub(crate) fn route_padding(&self, page: Page, width: f32) -> f32 {
        if matches!(page, P::Shop | P::Sale(_))
            || matches!(page, P::Game(i) if self.on_store_product(i))
        {
            store_padding(width)
        } else {
            page_padding(width)
        }
    }
}

#[core::prelude::v1::test]
fn storefront_keeps_a_centered_column_and_full_width_hero() {
    for width in 722..=3840 {
        let w = width as f32;
        let outer = store_padding(w);
        let inner = w - outer * 2.;
        let hero = w - 2. * page_padding(w);
        assert!(inner <= hero && inner <= 1680.);
        // At minimum window width the sidebar leaves 722px before margins.
        assert!(inner >= hero.min(700.) && inner >= 680.);
        assert_eq!(inner + 2. * outer, w);
        assert_eq!(hero - 2. * (outer - page_padding(w)), inner);
    }
    assert_eq!(store_padding(1280.), 80.);
    assert_eq!(store_padding(1920.), 120.);
}

pub(crate) fn navigation(height: f32) -> (f32, f32) {
    if height < 750. {
        (66., 40.)
    } else {
        (80., (height * 0.053).round().clamp(43., 49.))
    }
}

fn navigation_meter(x: f32, y: f32, w: f32, progress: f32) -> Div {
    rect(x, y, w, 3.)
        .rounded_full()
        .bg(rgb(EDGE))
        .child(rect(0., 0., w * progress, 3.).rounded_full().bg(rgb(GREEN)))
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
                            if crate::runtime::game_window::should_close(window, cx) {
                                window.remove_window();
                            }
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
            match self.region.single() {
                Some(Store::Steam) => "Поиск в Steam",
                Some(Store::Epic) => "Поиск в Epic Games",
                _ => "Поиск в Steam и Epic Games",
            }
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
    fn navigation_transfer(&self) -> Option<&library::downloads::Transfer> {
        use library::downloads::Phase;
        // Native queue entries can precede a running store download.
        let mut fallback = None;
        let mut best = 3;
        for t in &self.rt.transfers {
            let priority = match t.phase {
                Phase::Update => continue,
                Phase::Waiting => 1,
                Phase::Verifying if self.transfer_pending(t) => 1,
                Phase::Downloading | Phase::Staging | Phase::Verifying => 0,
                Phase::Paused | Phase::Queued => 2,
            };
            if priority < best && self.show_download(t) {
                if priority == 0 {
                    return Some(t);
                }
                fallback = Some(t);
                best = priority;
            }
        }
        fallback
    }

    fn navigation_status(&self, t: &library::downloads::Transfer) -> (&'static str, Option<f32>) {
        if let Some(local) = hub::LocalWork::for_transfer(t) {
            return (local.label(), local.fraction());
        }
        if self.transfer_pending(t) {
            return ("Подготовка", None);
        }
        if t.phase == library::downloads::Phase::Waiting {
            return ("Ожидание", None);
        }
        let progress = hub::stage_progress(t).filter(|&p| p > 0. || t.local_counts().is_some());
        (self.rt.installs.label(t), progress)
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
        for (i, (page, name)) in NAVIGATION.into_iter().enumerate() {
            let active = self.page == page
                || (matches!(self.page, P::EpicFriend(_)) && page == P::Friends)
                || (matches!(self.page, P::SteamProfile | P::EpicProfile | P::Inventory)
                    && page == P::Showcase)
                || (matches!(self.page, P::Community(_) | P::Contribution(_))
                    && page
                        == if self.rt.community.from_shop {
                            P::Shop
                        } else {
                            P::Games
                        })
                || (matches!(
                    self.page,
                    P::Sale(_) | P::Wishlist | P::Reviews(_) | P::Extras(_)
                ) && page == P::Shop)
                || (matches!(
                    self.page,
                    P::Downloads | P::Awards(_) | P::Cloud(_) | P::Captures(_)
                ) && page == P::Games)
                || self.page == P::Article
                    && page
                        == if self.rt.article.from_store {
                            P::Shop
                        } else {
                            P::Games
                        }
                || matches!(self.page,P::Game(g) if page==if self.on_store_product(g){P::Shop}else{P::Games});
            let col = if active { WHITE } else { SOFT };
            let unread = if page == P::Friends {
                self.rt.messenger.total_unread()
            } else {
                0
            };
            let mut item = rect(pad, nav_y + step * i as f32, inner, step - 4.)
                .rounded(px(11.))
                .child(rect(14., (step - 4.) / 2. - 10., 20., 20.).child(self.nav_symbol(i, 20.)))
                .child(label(
                    48.,
                    (step - 4.) / 2.,
                    inner - if unread > 0 { 109. } else { 66. },
                    name,
                    15.5,
                    MED,
                    col,
                ));
            item = item.bg(rgba(
                0xffffff00 | (motion::smooth(self.studio.nav[i]) * 30.) as u32,
            ));
            if unread > 0 {
                item = item.child(social::unread_pill(
                    inner - 8.,
                    (step - 4.) / 2.,
                    1.,
                    unread,
                ));
            } else if page == P::Friends && (self.rt.live || self.rt.epic_live) {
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
        if let Some(t) = self.navigation_transfer() {
            bottom -= 72.;
            let i = self.download_game(t);
            let name = i.map_or_else(|| t.title.clone(), |i| self.games[i].title.clone());
            let mut tile = rect(pad, bottom, inner, 62.)
                .rounded(px(11.))
                .bg(rgb(PANEL));
            if let Some(key) = i
                .map(|i| self.games[i].library_art(Cover))
                .filter(|&key| key != "custom")
            {
                tile = tile.child(rect(9., 8., 30., 45.).child(picture(key, Cover, 30., 45., 5.)));
            } else {
                tile = tile.child(glyph(14., 30., t.target.store().icon(), 20., SOFT));
            }
            let (phase, progress) = self.navigation_status(t);
            let note = progress.map_or_else(
                || phase.to_owned(),
                |v| {
                    let phase = if t.applying_changes() { "Применение" } else { phase };
                    format!("{} · {phase}", library::downloads::percent(v))
                },
            );
            tile = tile
                .child(label(48., 17., inner - 54., name, 14., BOLD, WHITE))
                .child(if t.applying_changes() && progress.is_none() && inner < 204. {
                    rect(48., 26., inner - 54., 32.)
                        .child(label(0., 8., inner - 54., "Применение", 11., MED, SOFT))
                        .child(label(0., 22., inner - 54., "изменений", 11., MED, SOFT))
                } else {
                    let size = if t.applying_changes() && inner < 204. { 11. } else { 12. };
                    label(48., 38., inner - 54., note, size, MED, SOFT)
                })
                .when_some(progress, |tile, p| {
                    tile.child(navigation_meter(48., 50., inner - 60., p))
                });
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
                                self.contact_status(i).0,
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
                            || self.rt.own_steam_activity()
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
            .child(click("profile", account, A::Show(D::Account), cx).hover(|e| e.bg(rgb(HOVER))))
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
    pub fn body(&self, w: f32, h: f32, cx: &mut Cx) -> (Div, f32, Option<shelves::LibraryRows>) {
        let pad = self.studio.pad;
        let inner = w - pad * 2.;
        let mut library = None;
        let (page, full) = match self.page {
            P::Games => self.library_view(inner, h, library.insert(self.library_rows()), cx),
            P::Home => self.home(inner, h, cx),
            P::Shop => self.browse(inner, h, cx),
            P::Extras(app) => self.extras_page(app, inner, h, cx),
            P::Awards(i) => self.awards_page(i, inner, h, cx),
            P::Captures(i) => self.captures_page(i, inner, h, cx),
            P::Inventory => self.inventory_page(inner, h, cx),
            P::Cloud(i) => self.cloud_page(i, inner, h, cx),
            P::Community(id) => self.hub_page(id, inner, h, cx),
            P::Contribution(id) => self.contribution_page(id, inner, h, cx),
            P::Article => self.article_page(inner, h, cx),
            P::Wishlist => self.wishlist_page(inner, h, cx),
            P::Reviews(app) => self.review_page(app, inner, h, cx),
            P::Sale(store) => self.sale_page(store, inner, h, cx),
            P::Game(i) => self.details(i, inner, h, cx),
            P::Downloads => self.downloads(inner, h, cx),
            P::Showcase | P::SteamProfile | P::EpicProfile => self.showcase(inner, h, cx),
            P::EpicFriend(_) => self.epic_friend_page(inner, h, cx),
            _ => self.other(inner, h, cx),
        };
        (
            rect(pad, -self.scroll, inner, full).child(page),
            full,
            library,
        )
    }
}

#[cfg(test)]
mod layout_tests {
    use super::{caption_rect, navigation, page_padding, sidebar_width};

    #[gpui::test]
    fn replacing_a_queue_row_cannot_inherit_a_cancel_click(cx: &mut gpui::TestAppContext) {
        use super::{Launcher, Target, D, P, TOP_NAV};
        use crate::library::downloads::{Phase, Transfer};
        use gpui::{point, px, size, MouseButton};

        let (app, ui) = cx.add_window_view(|window, cx| {
            let mut a = Launcher::new(cx.focus_handle(), std::time::Instant::now());
            window.focus(&a.focus, cx);
            a.rt = crate::runtime::Runtime::preview();
            a.rt.prefs.top_nav = true;
            a.motion = false;
            a.page = P::Downloads;
            for id in [42, 43] {
                let mut row = Transfer::pending(Target::Steam(id), format!("Game {id}"), Some('D'));
                row.phase = Phase::Queued;
                a.rt.installs.preview_running(row.clone());
                a.rt.transfers.push(row);
            }
            a
        });
        ui.simulate_resize(size(px(1280.), px(720.)));
        ui.run_until_parked();
        let pos = point(px(1280. - page_padding(1280.) - 89.), px(TOP_NAV + 244.));
        ui.simulate_mouse_down(pos, MouseButton::Left, Default::default());
        app.update(ui, |a, cx| {
            a.rt.transfers.swap(0, 1);
            cx.notify();
        });
        ui.run_until_parked();
        ui.simulate_mouse_up(pos, MouseButton::Left, Default::default());
        assert!(app.read_with(ui, |a, _| a.popup == D::None && a.rt.cancel_download.is_none()));
        ui.simulate_click(pos, Default::default());
        app.read_with(ui, |a, _| {
            assert!(a.popup == D::CancelDownload);
            assert_eq!(a.rt.cancel_download.as_ref().unwrap().1, "Game 43");
        });
    }

    #[gpui::test]
    fn steam_wallpaper_extends_under_the_blurred_navigation(cx: &mut gpui::TestAppContext) {
        use super::{Launcher, P, TOP_NAV};
        use gpui::{hsla, px, rgba, size};
        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut a = Launcher::new(cx.focus_handle(), std::time::Instant::now());
            a.rt = crate::runtime::Runtime::preview();
            a.rt.prefs.top_nav = true;
            a.rt.steam.id = Some(0x0110_0001_0000_0003);
            a.motion = false;
            a
        });
        ui.simulate_resize(size(px(1152.), px(720.)));
        for (page, friend, editing) in [
            (P::SteamProfile, None, false),
            (P::Showcase, Some(0x0110_0001_0000_0004), false),
            (P::Showcase, None, true),
        ] {
            app.update(ui, |a, cx| {
                a.page = page;
                a.rt.decorations.friend = friend;
                a.rt.decorations.editing = editing;
                cx.notify();
            });
            ui.run_until_parked();
            ui.update(|window, _| {
                let viewport = window.viewport_size().scale(window.scale_factor());
                let quads = window.painted_quads();
                let mut captures = quads
                    .iter()
                    .enumerate()
                    .filter(|(_, q)| q.background == hsla(0.71875, 0., 0.084, 0.997).into());
                let (index, menu) = captures
                    .next()
                    .expect("top navigation must use the D3D11 blur marker");
                assert!(captures.next().is_none());
                assert_eq!(menu.bounds.size.width, viewport.width);
                assert_eq!(
                    menu.bounds.size.height,
                    px(TOP_NAV).scale(window.scale_factor())
                );
                // Offline profiles have a viewport-sized gradient beneath their art.
                assert!(quads[..index].iter().any(|q| {
                    q.background.as_solid().is_none()
                        && q.bounds.size == viewport
                        && q.bounds.origin == menu.bounds.origin
                        && q.content_mask.bounds.top() <= menu.bounds.top()
                }));
                if editing {
                    assert!(quads.iter().any(|q| {
                        q.background == rgba(0x0d1117aa).into()
                            && q.bounds.top() == menu.bounds.bottom()
                            && q.bounds.bottom() == viewport.height
                    }));
                }
            });
        }
    }

    #[gpui::test]
    fn patch_local_navigation_follows_each_stage_without_reusing_traffic(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::{Launcher, Target};
        use crate::library::downloads::{Phase, Transfer};
        use gpui::AppContext;

        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        entity.update(cx, |a, _| {
            let mut t = Transfer::pending(Target::Steam(252490), "Rust".into(), Some('D'));
            t.native_update = true;
            t.phase = Phase::Verifying;
            t.logical_speed = Some(0);
            assert_eq!(a.navigation_status(&t), ("Проверка файлов", None));
            t.native_update = false;
            t.local_check = Some(crate::library::downloads::LocalCheck::Saved);
            assert_eq!(a.navigation_status(&t), ("Проверка кэша", None));
            t.staged = Some((10, 40));
            assert_eq!(a.navigation_status(&t), ("Проверка кэша", Some(0.25)));
            t.local_check = None;
            t.native_update = true;
            t.total = 56_000_000_000;
            t.done = 600_000_000;
            t.staged = Some((14_000_000_000, t.total));
            t.payload = Some((70_000_000, 140_000_000));
            assert_eq!(a.navigation_status(&t).1, Some(0.25));
            assert_eq!(t.display_counts(), (0, 0));

            t.phase = Phase::Downloading;
            assert_eq!(a.navigation_status(&t).1, Some(0.5));
            assert_eq!(t.display_counts(), (70_000_000, 140_000_000));

            t.phase = Phase::Verifying;
            t.payload = Some((140_000_000, 140_000_000));
            t.staged = Some((600_000_000, 800_000_000));
            assert_eq!(a.navigation_status(&t), ("Применение изменений", Some(0.75)));
            assert_eq!(t.display_counts(), (0, 0));
            t.staged = None;
            assert_eq!(a.navigation_status(&t).1, None);

            // External verification can retain unrelated stale counters.
            t.native_update = false;
            t.external_update = true;
            t.payload = None;
            t.logical_speed = None;
            t.staged = Some((12_000_000, 60_000_000));
            assert_eq!(a.navigation_status(&t).1, None);
            t.phase = Phase::Staging;
            assert_eq!(a.navigation_status(&t).1, Some(0.2));
        });
    }

    #[gpui::test]
    fn download_shortcuts_follow_active_game_on_small_windows(cx: &mut gpui::TestAppContext) {
        use super::{Launcher, Target, D, P};
        use crate::library::downloads::{Phase, Transfer};
        use gpui::{point, px, Modifiers};

        for upper in [true, false] {
            let (app, ui) = cx.add_window_view(|window, cx| {
                let mut a = Launcher::new(cx.focus_handle(), std::time::Instant::now());
                window.focus(&a.focus, cx);
                a.rt = crate::runtime::Runtime::preview();
                a.motion = false;
                a.rt.prefs.top_nav = upper;
                a.rt.name = "Длинное имя профиля".repeat(3);
                a.rt.updater.state = crate::update::State::Ready("2.0".into());
                let mut paused = Transfer::pending(Target::Steam(1), "Paused".into(), None);
                paused.phase = Phase::Paused;
                let waiting = Transfer::pending(Target::Steam(2), "Waiting".into(), None);
                a.rt.transfers = vec![paused, waiting];
                a
            });
            #[cfg(debug_assertions)]
            if upper {
                for width in [1366., 1266., 1130.] {
                    ui.simulate_resize(gpui::size(px(width), px(600.)));
                    ui.run_until_parked();
                    let logo = ui.debug_bounds("upper-dash").unwrap();
                    assert_eq!(logo.origin.x, px(15.));
                    assert_eq!(logo.size, gpui::size(px(116.), px(30.)));
                }
            }
            ui.simulate_resize(gpui::size(px(920.), px(600.)));
            ui.run_until_parked();
            #[cfg(debug_assertions)]
            if upper {
                let width = ui.debug_bounds("upper-dash").unwrap().size.width;
                assert!((px(60.)..=px(116.)).contains(&width));
            }
            app.update(ui, |a, cx| {
                let waiting = a.navigation_transfer().unwrap();
                assert_eq!(a.navigation_status(waiting), ("Ожидание", None));
                let mut active = Transfer::pending(Target::Steam(3), "Running".into(), None);
                active.phase = Phase::Downloading;
                active.done = 50;
                active.total = 100;
                a.rt.transfers.push(active);
                assert_eq!(
                    a.navigation_status(a.navigation_transfer().unwrap()).1,
                    Some(0.5)
                );
                cx.notify();
            });
            ui.run_until_parked();
            assert!(app.read_with(ui, |a, _| a.page == P::Home && a.popup == D::None));
            let (x, y) = if upper { (655., 27.) } else { (85., 411.) };
            ui.simulate_click(point(px(x), px(y)), Modifiers::default());
            ui.run_until_parked();
            assert!(app.read_with(ui, |a, _| a.page == P::Downloads));
            if upper {
                ui.simulate_click(point(px(724.), px(22.)), Modifiers::default());
                ui.run_until_parked();
                assert!(app.read_with(ui, |a, _| a.popup == D::Account));
            }
        }
    }

    #[test]
    fn library_art_follows_the_game_and_store_pages_keep_the_catalog_images() {
        use super::{art::Kind::*, ArtSource, Store, P};
        let mut game = crate::fixtures::library().remove(0);
        game.store = Store::Epic;
        game.key = "epic-catalog-test";
        let mut twin = game.clone();
        twin.uid.push_str("-other-edition");
        game.artwork = [
            Some("poster"),
            Some("banner"),
            Some("wordmark"),
            Some("icon"),
        ];

        for (kind, expected) in [
            (Cover, "poster"),
            (Small, "banner"),
            (Hero, "banner"),
            (Soft, "banner"),
            (Ambient, "banner"),
            (Logo, "wordmark"),
            (MistLogo, "wordmark"),
            (AppIcon(game.steam), "icon"),
        ] {
            for page in [P::Home, P::Games, P::Downloads] {
                assert_eq!(ArtSource::cards(page).key(&game, kind), expected);
                assert_eq!(ArtSource::cards(page).key(&twin, kind), game.key);
            }
            for page in [P::Shop, P::Wishlist] {
                assert_eq!(ArtSource::cards(page).key(&game, kind), game.key);
            }
            assert_eq!(ArtSource::from_store(true).key(&game, kind), game.key);
            assert_eq!(ArtSource::from_store(false).key(&game, kind), expected);
        }
        assert!(ArtSource::Original.embedded_title(&game));
        assert!(!ArtSource::Library.embedded_title(&game));
        game.artwork[1] = None;
        assert!(!ArtSource::Library.embedded_title(&game));
        game.artwork[2] = None;
        assert!(ArtSource::Library.embedded_title(&game));
        assert_eq!(ArtSource::Library.key(&game, Cover), "poster");
    }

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
