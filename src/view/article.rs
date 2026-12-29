use super::product_page::{lines, paragraph};
use super::*;
use crate::{article::State, article_data::Paragraph};
use gpui::StyledImage;

struct Block<'a> {
    text: &'a str,
    size: f32,
    line: f32,
    color: u32,
    weight: FontWeight,
    indent: f32,
    spacing: f32,
}

impl<'a> Block<'a> {
    fn new(part: &'a Paragraph, narrow: bool) -> Option<Self> {
        let body = if narrow { 16. } else { 18. };
        Some(match part {
            Paragraph::Illustration { .. } => return None,
            Paragraph::Heading(text) => Self {
                text,
                size: body + 6.,
                line: body + 15.,
                color: WHITE,
                weight: BOLD,
                indent: 0.,
                spacing: 16.,
            },
            Paragraph::Text(text) | Paragraph::Bullet(text) => {
                let bullet = matches!(part, Paragraph::Bullet(_));
                Self {
                    text,
                    size: body,
                    line: body + 10.,
                    color: BRIGHT,
                    weight: REG,
                    indent: if bullet { 24. } else { 0. },
                    spacing: if bullet { 9. } else { 17. },
                }
            }
        })
    }
}

pub(super) fn reader_text(
    mut d: Div,
    (x, mut y, body): (f32, f32, f32),
    (scroll, h): (f32, f32),
    narrow: bool,
    parts: &[Paragraph],
    layout: &mut (u32, Vec<usize>),
    cx: &Cx,
) -> (Div, f32) {
    if layout.0 != body.to_bits() {
        layout.0 = body.to_bits();
        layout.1 = parts
            .iter()
            .map(|p| {
                let Some(b) = Block::new(p, narrow) else {
                    return 0;
                };
                lines(b.text, body - b.indent, b.size, b.weight, cx).max(1)
            })
            .collect();
    }
    for (idx, (part, &n)) in parts.iter().zip(&layout.1).enumerate() {
        let Some(b) = Block::new(part, narrow) else {
            // Reserve the same space during loading and after layout. Only visible
            // images are submitted to GPUI, even in a very long walkthrough.
            if let Paragraph::Illustration { url, thumb } = part {
                let w = if *thumb { body.min(432.) } else { body };
                let height = (w * 9. / 16.).round();
                if y + height > scroll - 22. && y < scroll + h + 22. {
                    d = d.child(
                        art::guide_illustration(url, w, height)
                            .absolute()
                            .left(px(x + (body - w) * 0.5))
                            .top(px(y)),
                    );
                }
                y += height + 17.;
            }
            continue;
        };
        if idx > 0 && matches!(part, Paragraph::Heading(_)) {
            y += 14.;
        }
        let height = n as f32 * b.line;
        if y + height > scroll - 22. && y < scroll + h + 22. {
            if b.indent > 0. {
                d = d.child(
                    rect(x + 5., y + b.line * 0.5 - 2.5, 5., 5.)
                        .rounded_full()
                        .bg(rgb(SOFT)),
                );
            }
            d = d.child(
                paragraph(b.text, body - b.indent, b.size, b.line, n, b.color)
                    .font_weight(b.weight)
                    .left(px(x + b.indent))
                    .top(px(y)),
            );
        }
        y += height + b.spacing;
    }

    (d, y)
}

impl Launcher {
    // Both the moving and resting reader use the same fit and backing. A
    // wide photo must not switch from a cropped image to a letterbox on landing.
    pub(super) fn article_photo(&self, w: f32, h: f32, radius: f32) -> Div {
        let photo = rect(0., 0., w, h)
            .rounded(px(radius))
            .bg(rgb(PANEL))
            .overflow_hidden();
        if let Some(file) = self
            .rt
            .article
            .story
            .as_ref()
            .and_then(|s| s.image.as_ref())
        {
            photo.child(art::framed(img(file.clone()), w, h, radius).object_fit(ObjectFit::Contain))
        } else if let Some(key) = self
            .article_game()
            .map(|g| ArtSource::from_store(self.rt.article.from_store).key(g, Hero))
            .filter(|&key| key != "custom")
        {
            photo.child(picture(key, Hero, w, h, radius))
        } else {
            photo
        }
    }

    pub(super) fn article_page(&self, width: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let w = width.min(920.);
        let top = if self.rt.prefs.top_nav { 28. } else { 44. };
        let mut d = rect((width - w) * 0.5, 0., w, h).child(btn(
            "article-back",
            0.,
            top,
            42.,
            42.,
            "",
            "back",
            A::Back,
            cx,
        ));
        let reader = &self.rt.article;
        reader.hero.set(None);
        let Some(story) = reader.story.as_ref().filter(|_| self.article_available()) else {
            return (
                d.child(label(
                    60.,
                    top + 21.,
                    w - 60.,
                    "Новость недоступна",
                    20.,
                    MED,
                    SOFT,
                )),
                top + 90.,
            );
        };
        let game = self.article_game();
        let (icon_name, source) = if reader.app == 0 {
            ("epic", "Epic Games")
        } else {
            ("steam", "Steam")
        };
        let game_name = game
            .map(|g| g.title.as_str())
            .or_else(|| {
                self.rt
                    .product_data
                    .get(&reader.app)
                    .map(|p| p.title.as_str())
            })
            .filter(|s| !s.is_empty())
            .unwrap_or("Новости");
        let byline = if story.date.is_empty() {
            source.to_owned()
        } else {
            format!("{source}   ·   {}", story.date)
        };
        let original = if w > 590. { 190. } else { 44. };
        let art_source = ArtSource::from_store(reader.from_store);
        let title_x = if let Some(g) = game {
            d = d.child(rect(61., top, 42., 42.).child(picture(
                art_source.key(g, art::Kind::AppIcon(g.steam)),
                art::Kind::AppIcon(g.steam),
                42.,
                42.,
                10.,
            )));
            116.
        } else {
            62.
        };
        let head_w = w - title_x - original - 16.;
        d = d
            .child(label(
                title_x,
                top + 8.,
                head_w,
                game_name.to_owned(),
                17.,
                MED,
                WHITE,
            ))
            .child(glyph(title_x, top + 33., icon_name, 15., SOFT))
            .child(label(
                title_x + 21.,
                top + 33.,
                head_w - 21.,
                byline,
                14.,
                REG,
                SOFT,
            ))
            .child(btn(
                "article-original",
                w - original,
                top,
                original,
                42.,
                if original > 44. {
                    "Открыть оригинал"
                } else {
                    ""
                },
                "external",
                A::ReadOriginal,
                cx,
            ));

        let narrow = w < 700.;
        let (font_size, line_h) = if narrow { (27., 36.) } else { (34., 44.) };
        let title = reader.caption.as_str();
        let count = lines(title, w, font_size, BOLD, cx).max(1);
        let mut y = top + 77.;
        d = d.child(
            paragraph(title, w, font_size, line_h, count, WHITE)
                .font_weight(BOLD)
                .top(px(y)),
        );
        y += count as f32 * line_h + 23.;

        let cover = game.filter(|g| art_source.key(g, Hero) != "custom");
        if story.image.is_some() || cover.is_some() {
            let image_h = (w * if story.image.is_some() { 0.46 } else { 0.36 }).round();
            reader.hero.set(Some([
                self.studio.pad + (width - w) * 0.5,
                y - self.scroll,
                w,
                image_h,
            ]));
            // The transition still measures this rectangle, but paints the
            // photo once, at its interpolated position above the two pages.
            if self.scroll < y + image_h && self.studio.article_turn.is_none() {
                d = d.child(self.article_photo(w, image_h, 18.).top(px(y)));
            }
            y += image_h + 29.;
        } else {
            d = d.child(rect(0., y, w, 1.).bg(rgb(EDGE)));
            y += 24.;
        }
        let body = w.min(782.);
        let x = (w - body) / 2.;
        match &reader.state {
            State::Ready(parts) => {
                (d, y) = reader_text(
                    d,
                    (x, y, body),
                    (self.scroll, h),
                    narrow,
                    parts,
                    &mut reader.layout.borrow_mut(),
                    cx,
                );
            }
            State::Loading(_) => {
                d = d.child(label(
                    x,
                    y + 12.,
                    body,
                    "Загружаем новость…",
                    16.,
                    MED,
                    SOFT,
                ));
                y += 43.;
                for fraction in [1., 0.91, 0.73] {
                    d = d.child(
                        rect(x, y, body * fraction, 14.)
                            .rounded(px(6.))
                            .bg(rgb(HOVER)),
                    );
                    y += 28.;
                }
            }
            State::Failed(message) => {
                let n = lines(message, body - 76., 16., REG, cx).max(1);
                let height = 101. + n as f32 * 23.;
                d = d.child(
                    panel(x, y, body, height, 16.)
                        .child(glyph(21., 32., "info", 20., SOFT))
                        .child(
                            paragraph(message, body - 76., 16., 23., n, BRIGHT)
                                .left(px(52.))
                                .top(px(20.)),
                        )
                        .child(btn(
                            "article-retry",
                            52.,
                            height - 58.,
                            137.,
                            38.,
                            "Повторить",
                            "",
                            A::RetryArticle,
                            cx,
                        )),
                );
                y += height;
            }
            State::Empty => {}
        }
        (d, y + 56.)
    }
}
