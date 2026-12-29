//! The preview is read-only. Only the original form fields can be submitted.
use super::super::*;
use super::markup;
use crate::profile::editor::{exhibits::Key, format::Format};
use gpui::StyledText;

pub(super) fn toolbar(stamp: u64, slot: Option<Key>, width: f32, cx: &mut Cx) -> Div {
    let mut bar = rect(0., 0., width, 28.);
    let mut x = 0.;
    let gap = 4.;
    let edge = ((width - 94.) / 5.).clamp(22., 32.);
    for (n, (tag, caption)) in [
        (Format::Bold, "B"),
        (Format::Italic, "I"),
        (Format::Underline, "U"),
        (Format::Strike, "S"),
        (Format::Header, "H1"),
        (Format::Spoiler, "Спойлер"),
    ]
    .into_iter()
    .enumerate()
    {
        let w = if tag == Format::Spoiler {
            (width - x).min(78.)
        } else {
            edge
        };
        if w < 20. {
            continue;
        }
        let glyph = font(
            caption,
            if n >= 4 { 13. } else { 15. },
            if tag == Format::Bold { BOLD } else { MED },
            0xc5deed,
        );
        let glyph = match tag {
            Format::Italic => glyph.italic(),
            Format::Underline => glyph.underline(),
            Format::Strike => glyph.line_through(),
            _ => glyph,
        };
        bar = bar.child(
            rect(x, 0., w, 28.)
                .rounded(px(5.))
                .bg(rgba(0xffffff10))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph)
                .id(("steam-text-format", n))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(0x67c1f545)))
                .active(|s| s.bg(rgba(0x67c1f567)))
                .on_click(cx.listener(move |a, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(k) = slot {
                        a.format_exhibit(stamp, k, tag, cx);
                    } else {
                        a.format_summary(stamp, tag, cx);
                    }
                })),
        );
        x += w + gap;
    }
    if width - x > 64. {
        bar = bar.child(
            label(width - 64., 14., 64., "BBCode", 13., REG, MUTED).text_align(TextAlign::Right),
        );
    }
    bar
}

fn line_style(block: &markup::Line) -> (f32, f32, FontWeight, u32) {
    if block.heading {
        (18., 26., MED, 0x78cff8)
    } else if block.quote {
        (15., 22., REG, 0xaec4d0)
    } else {
        (15., 22., REG, 0xe0ebf4)
    }
}

// Use natural line wrapping inside a fixed viewport. Multi-line text and
// styled runs can change height without moving the editor's action buttons.
pub(super) fn summary(text: &str, width: f32, height: f32, token: u64, raw: bool) -> Div {
    preview(
        text,
        width,
        height,
        format!("summary-{token}-{raw}"),
        raw,
        None,
    )
}

pub(super) fn preview(
    text: &str,
    width: f32,
    height: f32,
    id: String,
    raw: bool,
    title: Option<&str>,
) -> Div {
    let mut reader = rect(0., 0., width, height)
        .rounded(px(7.))
        .bg(rgba(0x050c1566))
        .flex()
        .flex_col()
        .px(px(14.))
        .py(px(12.))
        .id(id)
        .overflow_y_scroll();
    if let Some(title) = title.filter(|s| !s.is_empty()) {
        reader = reader.child(
            div()
                .flex_none()
                .w_full()
                .text_size(px(16.))
                .line_height(px(22.))
                .text_color(rgb(WHITE))
                .font_weight(MED)
                .mb(px(8.))
                .child(title.to_owned()),
        );
    }
    if raw {
        reader = reader.child(
            div()
                .flex_none()
                .w_full()
                .text_size(px(15.))
                .line_height(px(22.))
                .text_color(rgb(SOFT))
                .child(text.to_owned()),
        );
    } else if text.is_empty() {
        reader = reader.child(font("Описание не указано", 15., REG, MUTED));
    } else {
        let blocks = if title.is_some() {
            markup::showcase(text)
        } else {
            markup::summary(text)
        };
        for block in blocks {
            let (size, line, weight, color) = line_style(&block);
            let content = div()
                .flex_none()
                .w_full()
                .text_size(px(size))
                .line_height(px(line))
                .text_color(rgb(color))
                .font_weight(weight)
                .when(block.quote, |el| {
                    el.border_l_2().border_color(rgba(0x67c1f5a0)).pl(px(12.))
                })
                .when(block.heading, |el| el.mb(px(4.)))
                .child(StyledText::new(block.text).with_highlights(block.highlights));
            reader = reader.child(content);
        }
    }
    rect(0., 0., width, height).child(reader)
}
