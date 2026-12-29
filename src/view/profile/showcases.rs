use super::*;
use crate::profile::shelves::Kind as Shelf;
use crate::profile::showcases::{Item, Kind, Showcase};
use crate::view::product_page::{lines, loading_tile, paragraph};
use visitor::sidebar::shelf_link;
mod slots;
use slots::{artwork, count_link, gallery, stat_size, Plan, Slot as Bounds};

const SUBDUED: u32 = 0x9b9b9b;
const BODY: u32 = 0xc4c4c4;

fn game_art(kind: Kind, Bounds { w, h, .. }: Bounds) -> [f32; 4] {
    let (width, height) = match kind {
        Kind::FavoriteGame | Kind::Review => {
            let width = (w * 0.38).min(184.);
            (width, width * 69. / 184.)
        }
        Kind::Completionist => (w, h - 40.),
        Kind::Replay => (w, h - 29.),
        _ => (w, h),
    };
    [0., 0., width, height]
}

fn backdrop(x: f32, y: f32, w: f32, h: f32) -> Div {
    rect(x, y, w, h).rounded(px(5.)).bg(rgba(0x0000004d))
}

// Steam keeps names and achievement descriptions in hover text. Keep this
// local to the same filtered item that supplied the image.
#[derive(Clone)]
struct Hint(String, String);

impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p(px(10.))
            .max_w(px(310.))
            .rounded(px(5.))
            .shadow_lg()
            .bg(rgb(0x20262d))
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(rgb(BODY))
            .child(div().text_color(rgb(WHITE)).child(self.0.clone()))
            .when(!self.1.is_empty(), |d| d.child(self.1.clone()))
    }
}

fn with_hint(button: Button, title: &str, detail: &str) -> Button {
    if title.is_empty() && detail.is_empty() {
        return button;
    }
    let hint = Hint(title.to_owned(), detail.to_owned());
    button.tooltip(move |_, cx| cx.new(|_| hint.clone()).into())
}

fn section_link(tile: Div, key: String, owner: u64, shelf: Shelf, cx: &mut Cx) -> Button {
    let hint = match shelf {
        Shelf::Badges => "Все значки",
        Shelf::Games => "Все игры",
        Shelf::Reviews => "Все обзоры",
        Shelf::Guides => "Все руководства",
        Shelf::Activity => "Недавняя активность",
    };
    with_hint(shelf_link(tile, key, owner, shelf, cx), hint, "")
}

struct Theme {
    kind: Kind,
    motion: bool,
}

impl Theme {
    fn image(&self, item: &Item, w: f32, h: f32, animation: Option<String>) -> Div {
        let radius = 3.;
        let mut frame = rect(0., 0., w, h).rounded(px(radius)).overflow_hidden();
        if self.kind.is_game() || gallery(self.kind) {
            frame = frame.bg(rgb(0x191b1e));
        }
        #[cfg(feature = "previews")]
        if item.image.is_empty() {
            let key = match item.app {
                1091500 => Some("cyberpunk"),
                367520 => Some("hollow-knight"),
                1174180 => Some("rdr2"),
                1145360 => Some("hades"),
                _ => None,
            };
            if let Some(key) = key {
                return frame.child(picture(key, Small, w, h, radius));
            }
        }
        let icon = match self.kind {
            Kind::FavoriteGame
            | Kind::GameCollector
            | Kind::Completionist
            | Kind::Replay
            | Kind::Review => "game",
            Kind::Group => "people",
            Kind::Guide | Kind::Guides => "books-solid",
            Kind::Items | Kind::Trades => "bag",
            Kind::Achievements | Kind::RareAchievements | Kind::Badges | Kind::Award => "trophy",
            _ => "grid",
        };
        let (tint, motion) = (0x9ca9b9_u32, self.motion);
        let fallback = move || {
            let size = w.min(h).min(70.) * 0.4;
            fade(w, h, 125., (tint << 8) | 0x21, (tint << 8) | 0x07, 1.)
                .rounded(px(radius))
                .child(glyph((w - size) / 2., h / 2., icon, size, tint))
                .into_any_element()
        };
        if item.image.is_empty() {
            return frame.child(fallback());
        }
        let still = (item.image.clone(), false);
        let animated = animation.as_ref().map(|_| (item.image.clone(), true));
        let image = img(move |win: &mut Window, cx: &mut App| {
            if let Some(key) = &animated {
                match wardrobe::cached(key, win, cx) {
                    // A GIF that exceeds the animation budget may still have a valid poster.
                    Some(Err(_)) => {}
                    result => return result,
                }
            }
            wardrobe::cached(&still, win, cx)
        });
        let image = art::framed(image, w, h, radius)
            .object_fit(if self.kind.is_game() {
                ObjectFit::Cover
            } else {
                ObjectFit::Contain
            })
            .with_loading(move || loading_tile(w, h, radius, motion).into_any_element())
            .with_fallback(fallback);
        if let Some(id) = animation {
            frame.child(image.id(id))
        } else {
            frame.child(image)
        }
    }

    fn tile(&self, item: &Item, title: &str, slot: Bounds, animation: Option<String>) -> Div {
        use Kind::*;
        let Bounds { x, y, w, h } = slot;
        let mut tile = rect(x, y, w, h).rounded(px(3.));
        if gallery(self.kind) {
            if count_link(item) {
                return tile.bg(rgb(0x222223)).child(
                    label(0., h / 2., w, title.to_owned(), 13., REG, WHITE)
                        .text_align(TextAlign::Center),
                );
            }
            tile = tile.bg(rgb(0x000000)).child(
                self.image(item, w - 2., h - 2., animation)
                    .left(px(1.))
                    .top(px(1.)),
            );
            if self.kind == Video {
                let size = (w * 0.28).min(h * 0.56).min(48.);
                tile = tile.child(glyph((w - size) / 2., h / 2., "play", size, WHITE));
            }
            return tile;
        }
        let image = |iw, ih| self.image(item, iw, ih, None);
        match self.kind {
            FavoriteGame | Review => {
                let [_, _, iw, ih] = game_art(self.kind, slot);
                let tx = iw + if w < 400. { 8. } else { 16. };
                let size = if w < 400. { 17. } else { 24. };
                let count = if item.detail.is_empty() { 2 } else { 1 };
                tile = tile.child(image(iw, ih)).child(
                    paragraph(title, w - tx, size, 29., count, WHITE)
                        .left(px(tx))
                        .top(px(10.)),
                );
                if !item.detail.is_empty() {
                    tile = tile.child(label(
                        tx,
                        50.,
                        w - tx,
                        item.detail.clone(),
                        17.,
                        REG,
                        SUBDUED,
                    ));
                }
            }
            Group => {
                let iw = (w * 0.4).min(h);
                let tx = iw + 9.;
                let name = font(
                    title.to_owned(),
                    if w < 400. { 17. } else { 24. },
                    REG,
                    WHITE,
                )
                .max_w(px(w - tx))
                .flex_none()
                .truncate();
                let heading = rect(tx, 0., w - tx, 32.)
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(name)
                    .when(!item.detail.is_empty(), |d| {
                        d.child(font(format!(" - {}", item.detail), 16., REG, 0x828282).truncate())
                    });
                tile = tile.child(image(iw, iw)).child(heading);
            }
            Guide | WorkshopCollection | Salien | Text | Other => {
                let iw = (w * 0.4).min(h);
                let tx = iw + 8.;
                tile = tile.child(image(iw, iw)).child(label(
                    tx,
                    17.,
                    w - tx,
                    title.to_owned(),
                    if w < 400. { 17. } else { 24. },
                    REG,
                    WHITE,
                ));
                if !item.detail.is_empty() {
                    tile = tile.child(label(
                        tx,
                        44.,
                        w - tx,
                        item.detail.clone(),
                        13.,
                        REG,
                        SUBDUED,
                    ));
                }
            }
            Guides => {
                let iw = ((w - 20.) * 0.25).min(66.);
                tile = tile
                    .bg(rgba(0x0000004d))
                    .child(image(iw, iw).left(px(10.)).top(px(10.)))
                    .child(
                        paragraph(title, w - iw - 28., 14., 18., 2, WHITE)
                            .left(px(iw + 18.))
                            .top(px(10.)),
                    )
                    .child(label(
                        iw + 18.,
                        58.,
                        w - iw - 28.,
                        item.detail.clone(),
                        13.,
                        REG,
                        0x828282,
                    ));
            }
            Completionist | Replay => {
                let [_, _, iw, ih] = game_art(self.kind, slot);
                let bar = h - ih;
                tile = tile.bg(rgba(0x0000004d)).child(image(iw, ih));
                if self.kind == Completionist {
                    tile = tile.child(glyph(9., h - 20., "trophy", 21., 0xe9c27c));
                }
                tile = tile.child(
                    label(
                        34.,
                        h - bar / 2.,
                        w - 42.,
                        item.detail.clone(),
                        14.,
                        BOLD,
                        WHITE,
                    )
                    .text_align(TextAlign::Right),
                );
            }
            Award => {
                tile = tile
                    .child(image(75., 75.).left(px((w - 75.) / 2.)).top(px(6.)))
                    .child(
                        label(0., 95., w, item.detail.clone(), 13., REG, BODY)
                            .text_align(TextAlign::Center),
                    );
            }
            Items | Trades => {
                tile = tile.bg(rgb(0x3a3a3a)).child(
                    image(w - 2., h - 2.)
                        .left(px(1.))
                        .top(px(1.))
                        .bg(rgb(0x191b1e)),
                );
            }
            RareAchievements => {
                tile = tile
                    .shadow(vec![BoxShadow {
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(12.),
                        spread_radius: px(1.),
                        color: rgba(0xffb84e66).into(),
                        inset: false,
                    }])
                    .child(image(w, h));
            }
            _ => tile = tile.child(image(w, h)),
        }
        tile
    }
}

// Statistics use natural content widths with a gap between adjacent counters.
// Reduce gaps and wrap into rows when a narrow profile cannot fit all labels.
fn text_width(value: &str, size: f32, cx: &Cx) -> f32 {
    let text = cx.text_system();
    let face = text.resolve_font(&gpui::font("Segoe UI"));
    value
        .chars()
        .map(|ch| {
            text.advance(face, px(size), ch)
                .map_or(size, |s| f32::from(s.width))
        })
        .sum::<f32>()
        .ceil()
        + 4.
}

fn counters(kind: Kind, area: Bounds, stats: &[(String, String)], index: usize, cx: &Cx) -> Div {
    let Bounds { x, y, w, h } = area;
    let (cols, size, _) = stat_size(kind, w, stats.len());
    let stride = h / stats.len().div_ceil(cols) as f32;
    let mut row = rect(x, y, w, h);
    let group = kind == Kind::Group;
    let compact = gallery(kind);
    let small = if group {
        if w < 400. {
            13.
        } else {
            16.
        }
    } else {
        size / 2.
    };
    for (r, slice) in stats.chunks(cols).enumerate() {
        let widths: Vec<_> = slice
            .iter()
            .map(|(value, caption)| {
                let number = text_width(value, size, cx);
                if compact {
                    number + 18.
                } else {
                    number.max(text_width(caption, small, cx))
                }
            })
            .collect();
        let total: f32 = widths.iter().sum();
        let gap: f32 = if compact {
            12.
        } else if group {
            22.
        } else {
            42.
        };
        let spaces = slice.len().saturating_sub(1) as f32;
        let gap = gap.min(((w - total) / spaces.max(1.)).max(5.));
        let scale = ((w - gap * spaces) / total).min(1.);
        let mut left = 0.;
        for (c, (value, caption)) in slice.iter().enumerate() {
            let i = r * cols + c;
            let cell = widths[c] * scale;
            let mut element = rect(left, r as f32 * stride, cell, stride);
            if compact {
                let key = caption.to_lowercase();
                let mark = if key.contains("коммент") || key.contains("comment") {
                    rect(0., 6., 13., 10.)
                        .rounded(px(2.))
                        .bg(rgb(SOFT))
                        .child(rect(2., 8., 3., 5.).rounded(px(1.)).bg(rgb(SOFT)))
                } else if key.contains("избран") || key.contains("favor") {
                    label(0., 12., 17., "★", 14., REG, SOFT)
                } else {
                    glyph(0., 12., "thumb-up", 14., SOFT)
                };
                element = element.child(mark).child(label(
                    18.,
                    12.,
                    cell - 18.,
                    value.clone(),
                    13.,
                    REG,
                    SOFT,
                ));
            } else {
                let color = match (group, i) {
                    (true, 1) => 0x8bc53f,
                    (true, 2) => 0x62a7e3,
                    _ => WHITE,
                };
                element = element
                    .child(label(0., size * 0.6, cell, value.clone(), size, REG, color))
                    .child(label(
                        0.,
                        stride - small * 0.68,
                        cell,
                        caption.clone(),
                        small,
                        REG,
                        SUBDUED,
                    ));
            }
            row = row.child(with_hint(
                element.id(format!("showcase-stat-{index}-{i}")),
                caption,
                value,
            ));
            left += cell + gap;
        }
    }
    row
}

// Keep the collapse button reachable even for a full Steam text field.
fn text_rows(count: usize, expanded: bool) -> (usize, bool) {
    if count <= 8 {
        return (count, false);
    }
    (count.min(if expanded { 18 } else { 8 }) + 2, true)
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn custom_text_viewport_keeps_the_toggle_below_the_reader() {
    assert_eq!(text_rows(8, false), (8, false));
    assert_eq!(text_rows(9, false), (10, true));
    assert_eq!(text_rows(9, true), (11, true));
    assert_eq!(text_rows(65, true), (20, true));
    assert_eq!(text_rows(65_536, true), (20, true));
}

fn text_reader(
    note: &str,
    area: Bounds,
    owner: u64,
    index: usize,
    expanded: bool,
    cx: &mut Cx,
) -> Div {
    let h = area.h - 36.;
    let tile = rect(area.x, area.y, area.w, area.h);
    let tile = if expanded {
        tile.child(
            rect(0., 0., area.w, h)
                .flex()
                .flex_col()
                .id(format!("showcase-text-{owner}-{index}"))
                .overflow_y_scroll()
                .child(
                    div()
                        .flex_none()
                        .w_full()
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .text_color(rgb(BODY))
                        .child(note.to_owned()),
                ),
        )
    } else {
        tile.child(paragraph(note, area.w, 13., 18., (h / 18.) as usize, BODY))
    };
    tile.child(
        label(
            0.,
            h + 18.,
            130.,
            if expanded {
                "Свернуть"
            } else {
                "Читать далее"
            },
            13.,
            MED,
            0x67c1f5,
        )
        .id(format!("showcase-text-toggle-{owner}-{index}"))
        .cursor_pointer()
        .hover(|style| style.underline())
        .on_click(cx.listener(move |me, _, _, cx| {
            cx.stop_propagation();
            me.toggle_showcase_text(owner, index);
            cx.notify();
        })),
    )
}

impl Launcher {
    pub(super) fn showcase_sections(
        &self,
        mut page: Div,
        w: f32,
        h: f32,
        mut y: f32,
        items: &[Showcase],
        allowed: &dyn Fn(u32, &str) -> bool,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let visible =
            |top: f32, height: f32| top + height > self.scroll - 48. && top < self.scroll + h + 64.;
        let motion = self.motion && self.rt.decorations.showcase_motion;
        let profile_id = self.profile_id();
        let accent = profile_id
            .and_then(|id| self.rt.decorations.get(id))
            .and_then(|d| d.accent);
        let mut animations = 0;
        for (index, showcase) in items.iter().enumerate() {
            let kind = showcase.kind;
            let mut entries: Vec<_> = showcase
                .items
                .iter()
                .filter(|item| allowed(item.app, &item.title))
                .collect();
            let filtered = entries.len() != showcase.items.len();
            if filtered && gallery(kind) {
                entries.retain(|item| !count_link(item));
            }
            let stats = if filtered {
                &[][..]
            } else {
                &showcase.stats[..]
            };
            let note = if gallery(kind) {
                entries
                    .first()
                    .filter(|item| !count_link(item))
                    .map_or("", |item| item.title.trim())
            } else if filtered {
                ""
            } else {
                showcase.description.trim()
            };
            if entries.is_empty() && stats.is_empty() && note.is_empty() {
                continue;
            }

            // .myart suppresses its header, so animated strips line up with the profile backdrop.
            let inset = if artwork(kind) { 15. } else { 60. };
            let expanded = kind == Kind::Text
                && profile_id
                    .and_then(|id| self.rt.decorations.get(id))
                    .is_some_and(|p| p.expanded_text.contains(&index));
            let mut expandable = false;
            let plan = Plan::new(kind, w - 20., &entries, stats.len(), |width| {
                if note.is_empty() {
                    0
                } else if kind == Kind::Text {
                    // Bound work for offscreen and collapsed showcases.
                    let count = if note.len() > 8192 || note.lines().nth(18).is_some() {
                        19
                    } else {
                        lines(note, width, 13., REG, cx).max(1)
                    };
                    let (rows, fold) = text_rows(count, expanded);
                    expandable = fold;
                    rows
                } else {
                    lines(note, width, 13., REG, cx).max(1)
                }
            });
            let height = inset + plan.height + 11.;
            if !visible(y, height) {
                y += height + 12.;
                continue;
            }
            let theme = Theme { kind, motion };
            let destination = self.showcase_shelf(kind, allowed);
            let mut section = backdrop(0., y, w, height).rounded(px(6.)).overflow_hidden();
            if !artwork(kind) {
                let heading = visitor::heading(w, &showcase.title, accent);
                section = if let Some((owner, shelf)) = destination {
                    section.child(section_link(
                        heading,
                        format!("showcase-heading-{index}"),
                        owner,
                        shelf,
                        cx,
                    ))
                } else {
                    section.child(heading)
                };
            }
            let mut body = rect(10., inset, w - 20., plan.height);
            for b in plan.backgrounds {
                body = body.child(backdrop(b.x, b.y, b.w, b.h));
            }
            if let Some(b) = plan.label {
                body = body.child(label(
                    b.x,
                    b.y + b.h / 2.,
                    b.w,
                    "Любимые игры",
                    13.,
                    REG,
                    0x898989,
                ));
            }
            for (i, slot) in plan.slots.into_iter().enumerate() {
                let row = y + inset + slot.y;
                if !visible(row, slot.h) {
                    continue;
                }
                let item = entries[i];
                let local = if kind.is_game() && item.unnamed_capsule() {
                    self.profile_title_if_visible(item.app, allowed)
                } else {
                    None
                };
                let title = local.as_deref().unwrap_or(&item.title);
                let clickable = kind.is_game() && item.app > 0 && !title.is_empty();
                // Only try animated decoding for visible artwork, never for off-screen prefetches.
                let animation = (motion
                    && animations < 2
                    && artwork(kind)
                    && row + slot.h > self.scroll
                    && row < self.scroll + h
                    && item.image.contains("/ugc/"))
                .then(|| {
                    animations += 1;
                    format!(
                        "steam-artwork-{}-{index}-{i}",
                        profile_id.unwrap_or_default()
                    )
                });
                let tile = theme.tile(item, title, slot, animation);
                let id = format!("steam-showcase-{index}-{i}");
                let album = profile_id.zip(crate::profile::gallery::Kind::showcase(kind));
                let button = if let Some((owner, Shelf::Badges)) = destination {
                    shelf_link(tile, id, owner, Shelf::Badges, cx)
                } else if let Some((owner, Shelf::Guides)) = destination {
                    if let Some(file) = item.guide {
                        tile.id(id)
                            .cursor_pointer()
                            .hover(|el| el.opacity(0.86))
                            .on_click(cx.listener(move |me, _, _, cx| {
                                me.open_showcase_guide(owner, index, file, cx);
                            }))
                    } else {
                        shelf_link(tile, id, owner, Shelf::Guides, cx)
                    }
                } else if clickable {
                    anchored_click(
                        id,
                        tile,
                        A::Ui(Cmd::Product(crate::studio::Product::Steam(item.app))),
                        cx,
                        Some(game_art(kind, slot)),
                    )
                    .hover(|style| style.opacity(0.86))
                } else if let Some((owner, album)) = album.filter(|_| {
                    count_link(item)
                        || item
                            .image
                            .starts_with("https://images.steamusercontent.com/ugc/")
                }) {
                    let url = item.image.clone();
                    tile.id(id)
                        .cursor_pointer()
                        .hover(|el| el.opacity(0.86))
                        .on_click(cx.listener(move |me, _, _, cx| {
                            if url.is_empty() {
                                me.open_profile_gallery(owner, album, cx);
                            } else {
                                me.open_showcase_photo(owner, index, &url, cx);
                            }
                        }))
                } else {
                    tile.id(id)
                };
                body = body.child(with_hint(button, title, &item.detail));
            }
            if expandable {
                body = body.child(text_reader(
                    note,
                    plan.notes,
                    profile_id.unwrap_or_default(),
                    index,
                    expanded,
                    cx,
                ));
            } else if !note.is_empty() {
                let b = plan.notes;
                body = body.child(
                    paragraph(note, b.w, 13., 18., (b.h / 18.) as usize, BODY)
                        .left(px(b.x))
                        .top(px(b.y)),
                );
            }
            if !stats.is_empty() {
                let counts = counters(kind, plan.counters, stats, index, cx);
                body = if let Some((owner, shelf)) = destination {
                    body.child(section_link(
                        counts,
                        format!("showcase-stats-{index}"),
                        owner,
                        shelf,
                        cx,
                    ))
                } else {
                    body.child(counts)
                };
            }
            page = page.child(section.child(body));
            y += height + 12.;
        }
        (page, y)
    }
}
