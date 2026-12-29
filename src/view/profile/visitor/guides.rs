//! Guide covers and excerpts on the public profile shelf.
use super::shelves::{control, PAD};
use super::*;
use crate::profile::{
    guides::Item,
    shelves::{Action, Reading, State},
};

pub(super) const HEIGHT: f32 = 140.;
const MARGIN: f32 = 14.;
const BLUE: u32 = 0x8dd3ff;
const STAR: u32 = 0xffd392;

fn cover(me: &Launcher, item: &Item, size: f32) -> Div {
    let mid = size / 2.;
    let frame = rect(MARGIN, (HEIGHT - size) / 2., size, size)
        .rounded(px(8.))
        .overflow_hidden();
    if item.image.is_empty() {
        if let Some(game) = me
            .games
            .iter()
            .find(|g| item.app != 0 && g.steam == item.app && !me.hidden(g))
        {
            return frame.child(crate::art::picture(
                game.key,
                crate::art::Kind::Cover,
                size,
                size,
                8.,
            ));
        }
        return frame.child(
            fade(size, size, 135., 0x8dd3ff26, 0x8dd3ff08, 1.).child(glyph(
                mid - 15.,
                mid,
                "books-solid",
                30.,
                BLUE,
            )),
        );
    }
    // Steam authors also upload wide illustrations. Keep text on the cover visible.
    let bare = item.image.split('?').next().unwrap_or_default();
    if let Some(img) = crate::art::guide_cover(bare, size) {
        let fallback = item.image.clone();
        return frame.child(
            img.object_fit(ObjectFit::Contain)
                .with_fallback(move || artwork(&fallback, size, size, false).into_any_element()),
        );
    }
    frame.child(artwork(&item.image, size, size, false))
}

fn game_title(item: &Item) -> String {
    if !item.game.is_empty() {
        return item.game.clone();
    }
    if item.app == 0 {
        "Сообщество Steam".into()
    } else {
        format!("Игра Steam №{}", item.app)
    }
}

pub(super) fn card(me: &Launcher, item: &Item, s: &State, w: f32, y: f32, cx: &mut Cx) -> Button {
    let size = (w * 0.18).round().clamp(72., HEIGHT - 2. * MARGIN);
    let x = size + 2. * MARGIN;
    let width = w - x - 46.;
    let stars = item.stars.filter(|n| (1..=5).contains(n));
    let game_w = width - if stars.is_some() { 64. } else { 0. };
    let heading = if item.title.is_empty() {
        "Руководство"
    } else {
        item.title.as_str()
    };
    let brief = !item.summary.is_empty();
    let rows = lines(heading, width, 17., MED, cx).clamp(1, if brief { 2 } else { 3 });
    let title_h = rows as f32 * 23.;
    let top = if brief {
        MARGIN
    } else {
        (HEIGHT - 24. - title_h) / 2.
    };
    let mut tile = rect(PAD, y, w, HEIGHT)
        .rounded(px(10.))
        .bg(rgba(CARD))
        .overflow_hidden()
        .child(cover(me, item, size))
        .child(label(x, top + 9., game_w, game_title(item), 13., MED, BLUE))
        .child(
            paragraph(heading, width, 17., 23., rows, WHITE)
                .font_weight(MED)
                .overflow_hidden()
                .left(px(x))
                .top(px(top + 24.)),
        )
        .child(glyph(w - 31., HEIGHT / 2., "right", 17., INK));
    if let Some(n) = stars {
        tile = tile.child(
            label(
                x + width - 56.,
                top + 9.,
                56.,
                format!("★ {n}/5"),
                14.,
                MED,
                STAR,
            )
            .text_right(),
        );
    }
    if brief {
        // Share four lines between the heading and excerpt at both window sizes.
        tile = tile.child(
            paragraph(&item.summary, width, 14., 19., 4 - rows, INK)
                .overflow_hidden()
                .left(px(x))
                .top(px(top + 29. + title_h)),
        );
    }
    control(
        tile,
        format!("shelf-guide-{}", item.id),
        s,
        Action::Guide(item.id),
        cx,
    )
}

pub(super) fn reader(
    me: &Launcher,
    mut d: Div,
    r: &Reading,
    s: &State,
    w: f32,
    mut y: f32,
    h: f32,
    cx: &mut Cx,
) -> (Div, f32) {
    let item = &r.item;
    let size = if w < 650. { 76. } else { 96. };
    let text_width = w - size - 3. * MARGIN;
    let title = if item.title.is_empty() {
        "Руководство Steam"
    } else {
        &item.title
    };
    let rows = lines(title, text_width, 21., MED, cx).clamp(1, 5);
    let height = (rows as f32 * 27. + 27.).max(size) + 2. * MARGIN;
    if y + height > me.scroll - 32. {
        let mut banner = rect(PAD, y, w, height)
            .rounded(px(11.))
            .overflow_hidden()
            .bg(rgba(CARD))
            .child(cover(me, item, size).top(px((height - size) / 2.)))
            .child(label(
                size + MARGIN * 2.,
                MARGIN + 10.,
                text_width - if item.stars.is_some() { 80. } else { 0. },
                game_title(item),
                14.,
                MED,
                BLUE,
            ))
            .child(
                paragraph(title, text_width, 21., 27., rows, WHITE)
                    .font_weight(MED)
                    .top(px(MARGIN + 27.))
                    .left(px(size + MARGIN * 2.))
                    .overflow_hidden(),
            );
        if let Some(stars) = item.stars.filter(|s| (1..=5).contains(s)) {
            banner = banner.child(
                label(
                    w - 89.,
                    MARGIN + 10.,
                    75.,
                    format!("★  {stars}/5"),
                    14.,
                    MED,
                    STAR,
                )
                .text_right(),
            );
        }
        d = d.child(banner);
    }
    y += height + 23.;
    let inset = (w * 0.06).floor();
    let x = PAD + inset;
    let width = w - 2. * inset;
    match &r.text {
        None => (d.child(me.loading_rows(x, y, width, 4)), y + 336.),
        Some(Err(message)) => {
            d = d.child(empty(
                x,
                y,
                width,
                "books-solid",
                "Не удалось прочитать руководство",
                message,
            ));
            let btn = rect(x, y + 116., 135., 37.)
                .rounded(px(8.))
                .bg(rgba(0xffffff1c))
                .child(glyph(14., 18.5, "refresh", 16., WHITE))
                .child(label(40., 18.5, 91., "Повторить", 14., MED, WHITE));
            (
                d.child(control(btn, "guide-retry", s, Action::Retry, cx)),
                y + 156.,
            )
        }
        Some(Ok(parts)) => crate::view::article::reader_text(
            d,
            (x, y, width),
            (me.scroll, h),
            width < 700.,
            parts,
            &mut r.layout.borrow_mut(),
            cx,
        ),
    }
}
