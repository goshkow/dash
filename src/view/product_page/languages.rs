use super::*;
use crate::product_data::languages::fallback;

const PREVIEW: usize = 5;

impl Launcher {
    pub(super) fn language_table(
        &self,
        data: &Details,
        from_epic: bool,
        w: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let matrix = !data.language_matrix.is_empty();
        let legacy;
        let rows = if matrix {
            &data.language_matrix
        } else {
            legacy = fallback(&data.languages, &data.audio);
            &legacy
        };
        if rows.is_empty() {
            return (div(), 0.);
        }

        let pad = if w < 335. {
            14.
        } else if w < 375. {
            16.
        } else {
            20.
        };
        let body = w - pad * 2. - 2.;
        let title_y = pad + 10.;
        let mut card = panel(0., 0., w, 0., CORNER);
        // Keep the labels and their checks on the same axis. Appdetails-only
        // rows can confirm voice acting, but provide no other per-column data.
        let columns = if !matrix {
            [
                ("", 0.),
                ("Озвучка", if data.audio.is_empty() { 0. } else { 66. }),
                ("", 0.),
            ]
        } else if w < 335. {
            [("Интерф.", 54.), ("Озвучка", 54.), ("Субт.", 38.)]
        } else if w < 375. {
            [("Интерфейс", 71.), ("Озвучка", 56.), ("Субтитры", 62.)]
        } else {
            let extra = ((w - 375.) / 6.).min(40.);
            [
                ("Интерфейс", 79. + extra),
                ("Озвучка", 64. + extra),
                ("Субтитры", 70. + extra),
            ]
        };
        let text_width = (body - columns.iter().map(|(_, width)| width).sum::<f32>() - 4.).max(40.);
        let mut x = pad + text_width + 4.;
        let mut centers = [0.; 3];
        for (index, (heading, width)) in columns.into_iter().enumerate() {
            if width > 0. {
                centers[index] = x + width * 0.5;
                card = card.child(
                    label(
                        x,
                        title_y,
                        width,
                        heading,
                        if w < 375. { 12. } else { 13. },
                        MED,
                        SOFT,
                    )
                    .text_align(TextAlign::Center),
                );
                x += width;
            }
        }
        let mut y = title_y + 23.;
        card = card
            .child(label(
                pad,
                title_y,
                text_width,
                if from_epic && !matrix {
                    "Языки в Epic Games"
                } else {
                    "Языки"
                },
                18.,
                BOLD,
                WHITE,
            ))
            .child(rect(pad, y, body, 1.).bg(rgb(EDGE)));
        y += 6.;

        let expanded = self.studio.product_languages;
        let visible = if expanded { rows.len() } else { PREVIEW };
        let size = if w < 375. { 13.5 } else { 14.5 };
        for lang in rows.iter().take(visible) {
            let count = lines(&lang.name, text_width, size, REG, cx).max(1);
            let h = 12. + count as f32 * 19.;
            card = card.child(
                paragraph(&lang.name, text_width, size, 19., count, BRIGHT)
                    .left(px(pad))
                    .top(px(y + 6.)),
            );
            for (center, yes) in
                centers
                    .into_iter()
                    .zip([lang.interface, lang.audio, lang.subtitles])
            {
                if center > 0. && yes {
                    card = card.child(glyph(center - 8., y + h * 0.5, "check", 16., WHITE));
                }
            }
            y += h;
        }
        if rows.len() > PREVIEW {
            let page = self.page;
            let (action, arrow) = if expanded {
                ("Свернуть".to_owned(), "up")
            } else {
                (format!("Все языки ({})", rows.len()), "down")
            };
            card = card.child(rect(pad, y + 6., body, 1.).bg(rgb(EDGE))).child(
                rect(8., y + 12., w - 18., 36.)
                    .id("product-languages")
                    .rounded(px(9.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .child(font(action, 14., MED, WHITE))
                    .child(icon(arrow, 15., SOFT))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(HOVER)))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        if app.page == page {
                            app.studio.product_languages = !expanded;
                            cx.notify();
                        }
                    })),
            );
            y += 56.;
        } else {
            y += pad - 4.;
        }
        (card.h(px(y)), y)
    }
}
