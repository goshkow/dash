//! Inline Steam developer copy. Measure once per response and width so an
//! animated clip can repaint without laying out the entire page every frame.
use super::*;
use crate::product_data::editorial::{Block, CopyBlock, Role, Story};
use std::sync::{Arc, Weak};

struct Row {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[derive(Default)]
pub(super) struct Layout {
    source: Weak<Vec<Block>>,
    width: f32,
    rows: Vec<Row>,
    height: f32,
    folded: f32,
}

fn typography(role: Role) -> (f32, f32, FontWeight, f32) {
    match role {
        Role::Section => (22., 30., BOLD, 0.),
        Role::Heading => (18., 25., MED, 0.),
        Role::Body => (16., 24., REG, 0.),
        Role::Item(index) => (16., 24., REG, if index.is_some() { 35. } else { 23. }),
        Role::Subitem => (15., 22., REG, 45.),
    }
}

impl Layout {
    fn measure(&mut self, story: &Story, w: f32, cx: &Cx) {
        let source = Arc::downgrade(&story.0);
        if self.width == w && self.source.ptr_eq(&source) {
            return;
        }
        self.source = source;
        self.width = w;
        self.rows.clear();
        let mut y = 0.;
        let mut folded = None;
        let mut prev = None;
        for block in story.0.iter() {
            let role = match block {
                Block::Copy(c) => Some(c.role),
                Block::Art(_) => None,
            };
            if y > 0. {
                y += match (prev, role) {
                    (_, Some(Role::Section)) => 32.,
                    (_, Some(Role::Heading)) => 22.,
                    (_, Some(Role::Subitem)) => 3.,
                    (Some(Role::Item(_) | Role::Subitem), Some(Role::Item(_))) => 7.,
                    (Some(Role::Heading), _) => 8.,
                    (None, None) => 8.,
                    _ => 14.,
                };
            }
            let row = match block {
                Block::Copy(c) => {
                    let (size, line, weight, x) = typography(c.role);
                    let weight = if c.emphasis.iter().any(|e| e.bold) && weight == REG {
                        MED
                    } else {
                        weight
                    };
                    let n = lines(&c.text, w - x, size, weight, cx);
                    Row {
                        x,
                        y,
                        w: w - x,
                        h: n.max(1) as f32 * line,
                    }
                }
                Block::Art(art) => {
                    // Long vertical posters often contain fine print. Preserve
                    // the supplied dimensions when the column is wider.
                    let width = w.min(f32::from(art.width));
                    let h = (width * f32::from(art.height) / f32::from(art.width))
                        .round()
                        .max(1.);
                    Row {
                        x: (w - width) * 0.5,
                        y,
                        w: width,
                        h,
                    }
                }
            };
            y += row.h;
            if folded.is_none() && y > 460. && !matches!(role, Some(Role::Section | Role::Heading))
            {
                // Prefer a complete paragraph or image to a cut through the artwork.
                folded = Some(if y > 850. && row.y > 320. {
                    row.y - 14.
                } else {
                    y.min(850.)
                });
            }
            self.rows.push(row);
            prev = role;
        }
        self.height = y;
        self.folded = folded.filter(|&end| y - end > 106.).unwrap_or(y);
    }

    fn clip<'a>(&self, story: &'a Story, top: f32, bottom: f32) -> &'a [String] {
        story
            .0
            .iter()
            .zip(&self.rows)
            .filter_map(|(block, row)| {
                let Block::Art(art) = block else { return None };
                let visible = (row.y + row.h).min(bottom) - row.y.max(top);
                (!art.sources.is_empty() && visible >= 48_f32.min(row.h * 0.5))
                    .then_some((visible, art.sources.as_slice()))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(&[], |(_, urls)| urls)
    }
}

fn copy_row(mut section: Div, row: &Row, copy: &CopyBlock) -> Div {
    let (size, line, weight, _) = typography(copy.role);
    if let Role::Item(number) = copy.role {
        section = section.child(match number {
            None => rect(5., row.y + line * 0.5 - 2.5, 5., 5.)
                .rounded_full()
                .bg(rgb(SOFT)),
            Some(n) => label(1., row.y + line * 0.5, 32., format!("{n}."), 15., MED, SOFT),
        });
    }
    let color = match copy.role {
        Role::Section | Role::Heading => WHITE,
        Role::Subitem => {
            section = section.child(rect(27., row.y + line * 0.5, 7., 1.).bg(rgb(MUTED)));
            SOFT
        }
        _ => BRIGHT,
    };
    let block = rect(row.x, row.y, row.w, row.h)
        .text_size(px(size))
        .line_height(px(line))
        .text_color(rgb(color))
        .font_weight(weight);
    let block = if copy.emphasis.is_empty() {
        block.child(display_text(copy.text.clone()))
    } else {
        let styled =
            StyledText::new(copy.text.clone()).with_highlights(copy.emphasis.iter().map(|e| {
                (
                    e.range.clone(),
                    HighlightStyle {
                        font_weight: e.bold.then_some(BOLD),
                        font_style: e.italic.then_some(FontStyle::Italic),
                        ..Default::default()
                    },
                )
            }));
        block.child(styled)
    };
    section.child(block)
}

impl Launcher {
    // One muted decoder follows the most visible developer clip. Other clips
    // retain their own posters. Never repaint a new clip with a previous frame.
    fn sync_editorial_video(&self, i: usize, urls: &[String], cx: &mut Cx) {
        if self.page != Page::Game(i) || self.rt.editorial_video.urls == urls {
            return;
        }
        let weak = cx.weak_entity();
        let urls = urls.to_vec();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |app, cx| {
                // The window can go to the tray between layout and this callback.
                if app.page == Page::Game(i)
                    && app.on_store_product(i)
                    && (urls.is_empty()
                        || app.rt.editorial_active && !app.rt.background_games.closing())
                {
                    app.rt.editorial_video.update_target(
                        &urls,
                        |app| &mut app.rt.editorial_video,
                        cx,
                    );
                }
            });
        });
    }

    pub(super) fn editorial_section(
        &self,
        i: usize,
        data: &Details,
        w: f32,
        (scroll, h): (f32, f32),
        cx: &mut Cx,
    ) -> (Div, f32) {
        let story = &data.editorial;
        if story.0.is_empty() {
            self.sync_editorial_video(i, &[], cx);
            return (div(), 0.);
        }
        let w = w.min(1000.);
        let layout = &mut self.rt.product_layout.borrow_mut().editorial;
        layout.measure(story, w, cx);
        let expanded = self.studio.description_expanded;
        let end = if expanded {
            layout.height
        } else {
            layout.folded
        };
        let bottom = (scroll + h).min(end);
        let active = if self.rt.editorial_active {
            layout.clip(story, scroll, bottom)
        } else {
            &[]
        };
        self.sync_editorial_video(i, active, cx);
        let mut content = rect(0., 0., w, end).overflow_hidden();
        for (block, row) in story.0.iter().zip(&layout.rows) {
            if row.y + row.h < scroll - 60. {
                continue;
            }
            if row.y >= end || row.y > bottom + 120. {
                break;
            }
            match block {
                Block::Copy(copy) => content = copy_row(content, row, copy),
                Block::Art(art) => {
                    let corner = CORNER.min(row.h * 0.1);
                    let player = &self.rt.editorial_video;
                    let frame = player.frame.as_ref().filter(|_| {
                        !active.is_empty() && art.sources == active && player.urls == active
                    });
                    let tile = if let Some(frame) = frame {
                        rect(0., 0., row.w, row.h)
                            .rounded(px(corner))
                            .overflow_hidden()
                            .child(
                                crate::art::framed(img(frame.clone()), row.w, row.h, corner)
                                    .object_fit(ObjectFit::Contain),
                            )
                    } else if !art.poster.is_empty() {
                        media_tile(&art.poster, row.w, row.h, corner, self.motion)
                    } else {
                        rect(0., 0., row.w, row.h)
                            .rounded(px(corner))
                            .bg(rgb(PANEL))
                    };
                    content = content.child(tile.left(px(row.x)).top(px(row.y)));
                }
            }
        }
        if layout.height <= layout.folded {
            return (content, end);
        }
        if !expanded && layout.rows.iter().any(|r| r.y < end && r.y + r.h > end) {
            content =
                content.child(fade(w, 70., 0., (BG << 8) | 255, BG << 8, 1.).top(px(end - 70.)));
        }
        let total = end + 58.;
        let (title, arrow) = if expanded {
            ("Свернуть", "up")
        } else {
            ("Показать полностью", "down")
        };
        let removed = layout.height - layout.folded;
        let start = self.scroll - scroll;
        let button = rect(0., end + 14., w, 44.)
            .id("editorial-expand")
            .rounded(px(11.))
            .bg(rgb(PANEL))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(font(title, 15., MED, WHITE))
            .child(icon(arrow, 17., SOFT))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(HOVER)))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                if app.page != Page::Game(i) {
                    return;
                }
                app.studio.description_expanded = !expanded;
                if expanded {
                    app.scroll = (app.scroll - removed)
                        .max(start - 12.)
                        .clamp(0., app.scroll.max(0.));
                }
                app.target = app.scroll;
                app.studio.scroll_velocity = 0.;
                cx.notify();
            }));
        (rect(0., 0., w, total).child(content).child(button), total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product_data::editorial::parse;
    use ::core::prelude::v1::test;
    use gpui::{AppContext, TestAppContext};
    use serde_json::json;

    #[gpui::test]
    fn tall_artwork_keeps_native_width_and_scales_down_on_narrow_pages(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |_, cx| {
            let story = parse(&json!({
                "about_the_game": "<img src='https://shared.fastly.steamstatic.com/story.avif' width=610 height=2134>"
            }));
            let mut layout = Layout::default();
            layout.measure(&story, 1000., cx);
            let row = layout.rows.last().unwrap();
            assert_eq!((row.x, row.w, row.h), (195., 610., 2134.));
            layout.measure(&story, 305., cx);
            let row = layout.rows.last().unwrap();
            assert_eq!((row.x, row.w, row.h), (0., 305., 1067.));
        });
    }

    #[gpui::test]
    fn folding_resizing_and_visible_clips_use_current_story(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let source = r#"<video width=960 height=480 src='https://shared.fastly.steamstatic.com/a.mp4'></video>
                <video width=960 height=480 src='https://shared.fastly.steamstatic.com/b.mp4'></video>"#;
            let mut data = Details {
                editorial: parse(&json!({"detailed_description":format!("{source}{}", "<p>Продолжение</p>".repeat(18))})),
                ..Default::default()
            };
            let folded = a.editorial_section(0, &data, 960., (0., 500.), cx).1;
            let snapshot = |a: &Launcher| {
                let cache = a.rt.product_layout.borrow();
                let layout = &cache.editorial;
                let clip = |top| layout.clip(&data.editorial, top, top + 400.);
                assert!(clip(0.)[0].ends_with("/a.mp4"));
                assert!(clip(550.)[0].ends_with("/b.mp4"));
                assert!(clip(1200.).is_empty());
                assert_eq!(layout.rows[1].h,480.);
                assert_eq!(layout.folded, layout.rows[1].y + 480.);
            };
            snapshot(a);
            a.studio.description_expanded = true;
            let expanded = a.editorial_section(0, &data, 960., (0., 500.), cx).1;
            assert!(expanded > folded);
            a.editorial_section(0, &data, 480., (0., 500.), cx);
            assert_eq!(a.rt.product_layout.borrow().editorial.rows[1].h,240.);
            data.editorial = parse(&json!({"about_the_game": "Короткое описание"}));
            assert!(a.rt.product_layout.borrow().editorial.source.upgrade().is_none());
            assert!(a.editorial_section(0, &data, 480., (0., 500.), cx).1 < 120.);
            assert_eq!(a.editorial_section(0, &Details::default(), 480., (0., 500.), cx).1,0.);
        });
    }
}
