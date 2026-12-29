//! Steam Community's review list, inside the native profile canvas.
use super::shelves::{control, PAD};
use super::*;
use crate::profile::{
    recommendations::Item,
    shelves::{Action, State},
};

const GAP: f32 = 10.;
const MARGIN: f32 = 14.;
const SUMMARY: usize = 4;
const LINE: f32 = 22.;
const BLUE: u32 = 0x8dd3ff;

struct Layout {
    compact: bool,
    capsule: f32,
    x: f32,
    width: f32,
    top: f32,
    vote: f32,
    body: f32,
    rows: usize,
    height: f32,
}

impl Layout {
    fn new(item: &Item, w: f32, expanded: bool, measure: impl FnOnce(f32) -> usize) -> Self {
        // Steam's 184×69 capsule sits left of the review on wide screens.
        // At smaller sizes it shares a row with the game title instead.
        let compact = w < 640.;
        let capsule = if compact { 128. } else { 184. };
        let x = if compact {
            MARGIN
        } else {
            capsule + 2. * MARGIN
        };
        let width = w - x - MARGIN;
        let top = MARGIN
            + if item.helpful.is_empty() && item.award.is_empty() {
                0.
            } else {
                35.
            };
        let vote = if compact { top + 60. } else { top };
        let body = vote + if item.date.is_empty() { 65. } else { 90. };
        let rows = if item.text.is_empty() {
            0
        } else {
            measure(width)
        };
        let visible = if expanded { rows } else { rows.min(SUMMARY) };
        let mut bottom = if rows == 0 {
            body - 11.
        } else {
            body + LINE * visible as f32
        };
        if rows > SUMMARY {
            bottom += 42.;
        }
        if !compact {
            bottom = bottom.max(top + 118.);
        }
        Self {
            compact,
            capsule,
            x,
            width,
            top,
            vote,
            body,
            rows,
            height: bottom + MARGIN,
        }
    }

    fn visible(&self, y: f32, scroll: f32, h: f32) -> bool {
        y + self.height >= scroll - 16. && y < scroll + h + 16.
    }
}

fn game_link(me: &Launcher, item: &Item, s: &State, layout: &Layout, cx: &mut Cx) -> Button {
    let game = me.games.iter().find(|g| g.steam == item.app);
    let title = if !item.title.is_empty() {
        item.title.clone()
    } else if let Some(game) = game {
        game.title.clone()
    } else {
        format!("Игра Steam №{}", item.app)
    };
    let w = layout.capsule;
    let h = w * 69. / 184.;
    let (width, height, tx, ty) = if layout.compact {
        (layout.width, h, w + 12., 3.)
    } else {
        (w, 118., 0., h + 7.)
    };
    let image = if let Some(g) = game.filter(|_| item.image.is_empty()) {
        rect(0., 0., w, h).child(picture(g.key, Small, w, h, 5.))
    } else {
        artwork(&item.image, w, h, false)
    };
    let link = rect(MARGIN, layout.top, width, height)
        .rounded(px(5.))
        .overflow_hidden()
        .child(image)
        .child(
            paragraph(&title, width - tx - 19., 14., 20., 2, WHITE)
                .font_weight(MED)
                .left(px(tx))
                .top(px(ty)),
        )
        .child(glyph(width - 14., ty + 10., "right", 14., INK));
    control(
        link,
        format!("profile-review-game-{}", item.app),
        s,
        Action::Game(item.app),
        cx,
    )
}

fn toggle(item: &Item, s: &State, x: f32, y: f32, open: bool, cx: &mut Cx) -> Button {
    let (caption, icon, w) = if open {
        ("Свернуть", "up", 112.)
    } else {
        ("Читать дальше", "down", 150.)
    };
    let button = rect(x, y, w, 32.)
        .rounded(px(5.))
        .bg(rgba(0xffffff12))
        .child(label(12., 16., w - 39., caption, 14., MED, BLUE))
        .child(glyph(w - 26., 16., icon, 14., BLUE));
    control(
        button,
        format!("profile-review-fold-{}", item.app),
        s,
        Action::Review(item.app),
        cx,
    )
}

fn card(
    me: &Launcher,
    item: &Item,
    s: &State,
    w: f32,
    y: f32,
    h: f32,
    l: &Layout,
    cx: &mut Cx,
) -> Div {
    let mut tile = rect(PAD, y, w, l.height)
        .rounded(px(7.))
        .bg(rgba(CARD))
        .overflow_hidden()
        .child(game_link(me, item, s, l, cx));
    if !item.helpful.is_empty() || !item.award.is_empty() {
        let mut header = rect(0., 0., w, 35.).bg(rgba(0xffffff0d));
        let reserve = if item.award.is_empty() { 0. } else { 150. };
        if !item.helpful.is_empty() {
            header = header.child(label(
                MARGIN,
                17.,
                w - reserve - 2. * MARGIN,
                item.helpful.clone(),
                13.,
                REG,
                INK,
            ));
        }
        if !item.award.is_empty() {
            header = header
                .child(glyph(w - 146., 17., "trophy", 15., 0xffcd85))
                .child(label(
                    w - 124.,
                    17.,
                    112.,
                    item.award.clone(),
                    13.,
                    MED,
                    0xffcd85,
                ));
        }
        tile = tile.child(header);
    }
    let (title, icon, color) = match item.positive {
        Some(true) => ("Рекомендую", "thumb-up", BLUE),
        Some(false) => ("Не рекомендую", "thumb-down", 0xffa19a),
        None => ("Обзор", "steam", INK),
    };
    let expanded = l.rows > SUMMARY && s.expanded.contains(&item.app);
    // On multi-screen reviews, expose the same action at the top until
    // that header scrolls out. Never show two collapse buttons at once.
    let fold_at_top = expanded && l.height - l.vote > h + 100. && me.scroll < y + l.vote + 54.;
    let mut header = rect(l.x, l.vote, l.width, 54.)
        .bg(rgba(0x00000042))
        .rounded(px(5.))
        .child(
            rect(0., 0., 48., 54.)
                .rounded(px(5.))
                .bg(rgba((color << 8) | 0x21))
                .child(glyph(11., 27., icon, 26., color)),
        );
    let space = l.width - 70. - if fold_at_top { 118. } else { 0. };
    let mid = if item.playtime.is_empty() { 27. } else { 16. };
    header = header.child(label(60., mid, space, title, 16., MED, color));
    if !item.playtime.is_empty() {
        header = header.child(label(60., 38., space, item.playtime.clone(), 13., REG, INK));
    }
    if fold_at_top {
        header = header.child(toggle(item, s, l.width - 118., 11., true, cx));
    }
    tile = tile.child(header);
    if !item.date.is_empty() {
        tile = tile.child(label(
            l.x,
            l.vote + 73.,
            l.width,
            item.date.clone(),
            13.,
            REG,
            INK,
        ));
    }
    if l.rows > 0 {
        let shown = if expanded {
            l.rows
        } else {
            l.rows.min(SUMMARY)
        };
        tile = tile.child(
            paragraph(&item.text, l.width, 15., LINE, shown, 0xe2e6eb)
                .left(px(l.x))
                .top(px(l.body)),
        );
        if l.rows > SUMMARY && !fold_at_top {
            tile = tile.child(toggle(item, s, l.x, l.height - MARGIN - 32., expanded, cx));
        }
    }
    tile
}

pub(super) fn rows(
    me: &Launcher,
    mut d: Div,
    s: &State,
    items: &[Item],
    w: f32,
    top: f32,
    h: f32,
    cx: &mut Cx,
) -> (Div, f32) {
    let mut y = top;
    let mut cache = s.review_layout.borrow_mut();
    for item in items {
        let layout = Layout::new(item, w, s.expanded.contains(&item.app), |width| {
            let cached = cache.entry(item.app).or_default();
            if cached.0 != width.to_bits() {
                *cached = (
                    width.to_bits(),
                    lines(&item.text, width, 15., REG, cx).max(1),
                );
            }
            cached.1
        });
        if layout.visible(y, me.scroll, h) {
            d = d.child(card(me, item, s, w, y, h, &layout, cx));
        }
        y += layout.height + GAP;
    }
    (d, y)
}

#[cfg(test)]
mod tests {
    use super::{Item, Layout, LINE, MARGIN};

    #[test]
    fn review_columns_stack_without_clipping_and_skip_offscreen_rows() {
        let item = Item {
            text: "Обзор".into(),
            date: "Вчера".into(),
            helpful: "Полезно".into(),
            ..Default::default()
        };
        for width in [460., 639., 640., 936.] {
            let folded = Layout::new(&item, width, false, |_| 120);
            let full = Layout::new(&item, width, true, |_| 120);
            assert!(folded.width >= 400.);
            assert!(folded.x + folded.width <= width - MARGIN);
            assert!(folded.top >= 35.);
            if folded.compact {
                assert!(folded.vote > folded.top + folded.capsule * 69. / 184.);
            } else {
                assert!(folded.x > MARGIN + folded.capsule);
            }
            assert_eq!(folded.height, folded.body + 4. * LINE + 42. + MARGIN);
            assert_eq!(full.height, full.body + 120. * LINE + 42. + MARGIN);
            assert!(full.visible(50., 2000., 600.));
            assert!(!folded.visible(50., 2000., 600.));
            assert!(!full.visible(2700., 2000., 600.));
        }
    }

    #[test]
    fn missing_metadata_does_not_reserve_an_empty_header_or_body() {
        for width in [540., 900.] {
            let layout = Layout::new(&Item::default(), width, false, |_| unreachable!());
            assert_eq!(layout.top, MARGIN);
            assert_eq!(layout.rows, 0);
            assert!(layout.height >= layout.vote + 54. + MARGIN);
            assert!(layout.height >= layout.top + layout.capsule * 69. / 184. + MARGIN);
        }
    }
}
