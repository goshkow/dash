use super::*;
use crate::couch::basket::{Caption, Row};

struct Columns {
    start: f32,
    end: f32,
    price: f32,
    sale: bool,
}

fn columns(width: f32, s: f32, art: bool, sale: bool) -> Columns {
    let start = if art { 128. } else { 58. } * s;
    let end = width - 18. * s;
    let price = (144. * s).min(width * 0.29);
    let sale = sale && end - start - price >= 350. * s;
    Columns {
        start,
        end,
        price,
        sale,
    }
}

pub(super) fn product_row(
    mut item: Div,
    width: f32,
    s: f32,
    symbol: &str,
    title: &str,
    row: &Row,
    selected: bool,
) -> Div {
    let c = columns(width, s, row.art.is_some(), row.discount > 0);
    let fg = if selected { NIGHT } else { WHITE };
    let text = if selected { 0x464e60 } else { SILVER };
    let accent = if selected { 0x156538 } else { 0xa6e598 };
    let mid = 38. * s;
    let left_price = c.end - c.price;
    let available = left_price - c.start - if c.sale { 94. } else { 10. } * s;
    if let Some(key) = row.art {
        item = item.child(rect(11. * s, 11. * s, 102. * s, 54. * s).child(picture(
            key,
            Small,
            102. * s,
            54. * s,
            8. * s,
        )));
    } else {
        item = item.child(glyph(18. * s, mid, symbol, 25. * s, fg));
    }
    if c.sale {
        item = item.child(
            rect(left_price - 82. * s, 21. * s, 74. * s, 34. * s)
                .rounded(px(10. * s))
                .bg(rgba(if selected { 0x39894224 } else { 0x83cc6633 }))
                .child(
                    label(
                        0.,
                        17. * s,
                        74. * s,
                        format!("−{}%", row.discount),
                        17. * s,
                        BOLD,
                        accent,
                    )
                    .text_center(),
                ),
        );
    }
    if let Some(caption) = &row.caption {
        let text_above = match caption {
            Caption::Previous(was) => was.as_str(),
            Caption::Added => "При добавлении",
            Caption::Subtotal => "Подытог",
        };
        let node = label(
            left_price,
            22. * s,
            c.price,
            text_above.to_owned(),
            15. * s,
            MED,
            text,
        )
        .text_right();
        item = item.child(if matches!(caption, Caption::Previous(_)) {
            node.line_through()
        } else {
            node
        });
    }
    let y = if row.caption.is_some() { 49. * s } else { mid };
    // Edition names often differ only at the end. Reserve two lines without
    // displacing the price or the store caption.
    let name = rect(c.start, 3. * s, available, 44. * s)
        .flex()
        .items_center()
        .overflow_hidden()
        .child(
            div()
                .w_full()
                .text_size(px(18.5 * s))
                .font_weight(BOLD)
                .line_height(px(21. * s))
                .line_clamp(2)
                .text_color(rgb(fg))
                .child(display_text(title.to_owned())),
        );
    item.child(name)
        .child(label(
            c.start,
            58. * s,
            available,
            row.detail.clone(),
            15. * s,
            MED,
            text,
        ))
        .child(
            label(
                left_price,
                y,
                c.price,
                row.price.clone(),
                20. * s,
                BOLD,
                if row.discount > 0 { accent } else { fg },
            )
            .text_right(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn price_and_discount_leave_room_for_the_product_and_focus() {
        for (w, h) in [(920., 560.), (1280., 720.), (1920., 1080.), (3840., 2160.)] {
            let l = Layout::new(w, h, Tab::Store);
            let s = l.scale;
            let width = (820. * s).min(w - 2. * l.pad) - 60. * s;
            for art in [true, false] {
                let c = columns(width, s, art, true);
                assert!(c.sale && c.end <= width && c.price >= 140. * s);
                assert!(c.end - c.start - c.price - 94. * s > 300. * s);
                assert!(h >= (124. + 96. + 3. * 82. + 74.) * s);
            }
        }
    }
}
