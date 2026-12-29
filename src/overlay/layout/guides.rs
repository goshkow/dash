use super::*;
use crate::overlay::reading::{Browser, Command};
use crate::{
    article_data::Paragraph,
    guides::{Guide, Language, Sort},
};

fn text(value: impl Into<SharedString>, size: f32, line: f32, color: u32) -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex_none()
        .text_size(px(size))
        .line_height(px(line))
        .text_color(rgb(color))
        .child(value.into())
}

fn back(label: &'static str, cx: &Context<Panel>) -> Stateful<Div> {
    button(
        "guides-back",
        row()
            .h(px(32.))
            .gap(px(5.))
            .pr(px(7.))
            .child(icon("left", 16.))
            .child(title(label, 15., WHITE)),
        Intent::Guide(Command::Back),
        cx,
    )
}

fn select(
    id: &'static str,
    caption: &'static str,
    command: Command,
    busy: bool,
    cx: &Context<Panel>,
) -> AnyElement {
    let content = row()
        .px(px(9.))
        .h(px(30.))
        .gap(px(6.))
        .bg(rgb(SURFACE))
        .child(title(caption, 13., WHITE))
        .child(icon("sort", 13.).text_color(rgb(DIM)));
    if busy {
        content.rounded(px(9.)).opacity(0.7).into_any_element()
    } else {
        button(id, content, Intent::Guide(command), cx).into_any_element()
    }
}

fn entry(guide: &Guide, selected: bool, cx: &Context<Panel>) -> Stateful<Div> {
    let mut details = column().flex_1().gap(px(4.)).child(
        text(guide.title.clone(), 15., 20., WHITE)
            .font_weight(FontWeight::SEMIBOLD)
            .line_clamp(2)
            .overflow_hidden(),
    );
    if !guide.author.is_empty() {
        details = details.child(small(guide.author.clone()).text_color(rgb(ACCENT)));
    }
    if !guide.summary.is_empty() && guide.summary != guide.title {
        details = details.child(
            text(guide.summary.clone(), 14., 19., DIM)
                .line_clamp(2)
                .overflow_hidden(),
        );
    }
    button(
        ("read-guide", guide.id),
        row()
            .w_full()
            .flex_none()
            .gap(px(13.))
            .px(px(15.))
            .py(px(11.))
            .bg(rgb(if selected { SELECTED } else { SURFACE }))
            .children(
                guide
                    .image
                    .as_deref()
                    .and_then(|url| art::guide_cover(url, 62.)),
            )
            .child(details)
            .child(icon("right", 17.).text_color(rgb(DIM))),
        Intent::Guide(Command::Read(guide.id)),
        cx,
    )
}

fn picture(url: &str, width: f32, height: f32) -> Div {
    #[cfg(any(test, feature = "previews"))]
    if matches!(url, "arc/hero.jpg" | "arc/news1.jpg") {
        return row().w(px(width)).h(px(height)).flex_none().child(
            art::framed(img(url.to_owned()), width, height, 10.).object_fit(ObjectFit::Contain),
        );
    }
    art::guide_illustration(url, width, height)
}

fn paragraph(
    part: &Paragraph,
    n: usize,
    b: &Browser,
    width: f32,
    size: f32,
    cx: &Context<Panel>,
) -> Div {
    let line = (size * 1.53).round();
    match part {
        Paragraph::Illustration { url, thumb } => {
            let w = if *thumb { width.min(432.) } else { width };
            let h = (w * 9. / 16.).round();
            row()
                .w_full()
                .h(px(h))
                .flex_none()
                .justify_center()
                .when(b.picture_visible(n), |d| {
                    d.child(button(
                        ("guide-picture", n),
                        div()
                            .relative()
                            .w(px(w))
                            .h(px(h))
                            .bg(rgb(SURFACE))
                            .child(picture(url, w, h))
                            .child(
                                row_center(30.)
                                    .absolute()
                                    .bottom(px(8.))
                                    .right(px(8.))
                                    .bg(rgba(0x151515da))
                                    .child(icon("expand", 16.)),
                            ),
                        Intent::Guide(Command::Jump(b.article.unwrap_or_default(), n)),
                        cx,
                    ))
                })
        }
        Paragraph::Heading(s) => text(s.clone(), size + 4., line + 4., WHITE)
            .mt(px(9.))
            .font_weight(FontWeight::SEMIBOLD),
        Paragraph::Text(s) => text(s.clone(), size, line, ACCENT),
        Paragraph::Bullet(s) => row()
            .items_start()
            .flex_none()
            .w_full()
            .gap(px(10.))
            .pl(px(4.))
            .child(
                div()
                    .mt(px((line - 5.) * 0.5))
                    .size(px(5.))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(ACCENT)),
            )
            .child(column().flex_1().child(text(s.clone(), size, line, ACCENT))),
    }
}

fn control(
    id: &'static str,
    label: impl Into<SharedString>,
    command: Command,
    enabled: bool,
    cx: &Context<Panel>,
) -> AnyElement {
    let body = row()
        .h(px(32.))
        .flex_none()
        .justify_center()
        .gap(px(5.))
        .px(px(9.))
        .bg(rgb(SURFACE))
        .rounded(px(9.))
        .when(command == Command::Contents, |d| d.child(icon("list", 14.)))
        .when(command == Command::Picture, |d| {
            d.child(icon("camera", 14.))
        })
        .child(title(label, 14., WHITE));
    if enabled {
        button(id, body, Intent::Guide(command), cx).into_any_element()
    } else {
        body.opacity(0.42).into_any_element()
    }
}

fn contents(b: &Browser, guide: &Guide, cx: &Context<Panel>) -> Div {
    let rows = b.headings.iter().enumerate().filter_map(|(chapter, &n)| {
        let Paragraph::Heading(label) = b.paragraphs.get(n)? else {
            return None;
        };
        Some(button(
            ("guide-chapter", n),
            row()
                .w_full()
                .gap(px(10.))
                .flex_none()
                .p(px(12.))
                .bg(rgb(if b.chapter == chapter {
                    SELECTED
                } else {
                    SURFACE
                }))
                .child(title(format!("{:02}", chapter + 1), 13., DIM).flex_none())
                .child(
                    column()
                        .flex_1()
                        .child(text(label.clone(), 16., 22., WHITE)),
                )
                .child(icon("right", 14.).text_color(rgb(DIM))),
            Intent::Guide(Command::Jump(guide.id, n)),
            cx,
        ))
    });
    column()
        .flex_1()
        .w_full()
        .gap(px(10.))
        .child(
            row()
                .gap(px(10.))
                .flex_none()
                .child(back("К тексту", cx))
                .child(title(guide.title.clone(), 14., SOFT).flex_1().min_w_0()),
        )
        .child(title(format!("Разделы · {}", b.headings.len()), 19., WHITE).flex_none())
        .child(
            column()
                .flex_1()
                .gap(px(6.))
                .id("guide-contents")
                .overflow_y_scroll()
                .track_scroll(&b.contents_scroll)
                .children(rows),
        )
}

fn image_view(b: &Browser, index: usize, width: f32, height: f32, cx: &Context<Panel>) -> Div {
    let Some(Paragraph::Illustration { url, .. }) =
        b.pictures.get(index).and_then(|&n| b.paragraphs.get(n))
    else {
        return column().child(back("К тексту", cx));
    };
    let bounds = b.image_scroll.bounds().size;
    let scale = if b.zoomed { 2. } else { 1. };
    let w = width * scale;
    let h = if bounds.height > px(0.) {
        f32::from(bounds.height)
    } else {
        (height - 82.).max(60.)
    } * scale;
    let scroll = b.image_scroll.clone();
    let center = b.zoomed && bounds.height <= px(0.);
    let frame = column()
        .flex_1()
        .w_full()
        .rounded(px(10.))
        .bg(rgba(0x080808b3))
        .id("guide-image-scroll")
        .overflow_scroll()
        .track_scroll(&b.image_scroll)
        .child(button(
            "guide-toggle-zoom",
            div()
                .w(px(w))
                .h(px(h))
                .flex_none()
                .child(picture(url, w, h)),
            Intent::Guide(Command::Activate),
            cx,
        ));
    let bar = row()
        .flex_none()
        .gap(px(6.))
        .child(back("К тексту", cx))
        .child(div().flex_1())
        .child(small(format!("{} / {}", index + 1, b.pictures.len())).flex_none())
        .child(control(
            "guide-scale",
            if b.zoomed { "Вписать" } else { "200%" },
            Command::Activate,
            true,
            cx,
        ));
    let nav = row()
        .flex_none()
        .justify_center()
        .gap(px(8.))
        .child(control(
            "guide-prev-image",
            "←",
            Command::Step(-1),
            b.zoomed || index > 0,
            cx,
        ))
        .when(b.zoomed, |d| {
            d.child(control("guide-image-up", "↑", Command::Move(-1), true, cx))
                .child(control("guide-image-down", "↓", Command::Move(1), true, cx))
        })
        .when(!b.zoomed, |d| d.child(small("Нажмите для увеличения")))
        .child(control(
            "guide-next-image",
            "→",
            Command::Step(1),
            b.zoomed || index + 1 < b.pictures.len(),
            cx,
        ));
    column()
        .flex_1()
        .gap(px(8.))
        .w_full()
        .child(bar)
        .child(frame)
        .child(nav)
        .on_children_prepainted(move |_, window, _| {
            if scroll.bounds().size != bounds {
                if center {
                    let size = scroll.bounds().size;
                    scroll.set_offset(point(-size.width * 0.5, -size.height * 0.5));
                }
                window.request_animation_frame();
            }
        })
}

impl Panel {
    pub(in crate::overlay) fn guides_view(
        &mut self,
        _game: &Game,
        width: f32,
        height: f32,
        cx: &Context<Self>,
    ) -> Div {
        let smooth = workspace::should_animate(self.owner.read(cx));
        let animating = self.reading.animate(smooth);
        let browser = &self.reading;
        if let Some(guide) = browser.selected() {
            if browser.contents {
                return contents(browser, guide, cx);
            }
            if let Some(index) = browser.image {
                return image_view(browser, index, width, height, cx);
            }
        }
        let mut area = column().flex_1().w_full().gap(px(9.));
        if browser.article.is_some() {
            let toolbar = row()
                .flex_none()
                .gap(px(6.))
                .child(back("К списку", cx))
                .child(div().flex_1())
                .when(!browser.headings.is_empty(), |d| {
                    d.child(control(
                        "guide-sections",
                        if width >= 374. {
                            "Разделы".to_owned()
                        } else {
                            browser.headings.len().to_string()
                        },
                        Command::Contents,
                        true,
                        cx,
                    ))
                })
                .when(!browser.pictures.is_empty(), |d| {
                    d.child(control(
                        "guide-images",
                        browser.pictures.len().to_string(),
                        Command::Picture,
                        true,
                        cx,
                    ))
                })
                .when(!browser.paragraphs.is_empty(), |d| {
                    d.child(control(
                        "guide-smaller",
                        "А−",
                        Command::TextSize(-1),
                        browser.font_step > -1,
                        cx,
                    ))
                    .child(control(
                        "guide-bigger",
                        "А+",
                        Command::TextSize(1),
                        browser.font_step < 2,
                        cx,
                    ))
                });
            area = area.child(toolbar);
        } else {
            let language = match browser.query.language {
                Language::Russian => "На русском",
                Language::All => "Все языки",
            };
            let sort = match browser.query.sort {
                Sort::Popular => "Популярные",
                Sort::Recent => "Новые",
            };
            let toolbar = row()
                .w_full()
                .flex_none()
                .gap(px(7.))
                .child(back(
                    if self.workspace.active || width < 380. {
                        "Назад"
                    } else {
                        "Руководства"
                    },
                    cx,
                ))
                .child(div().flex_1())
                .child(select(
                    "guide-language",
                    language,
                    Command::Language,
                    browser.busy(),
                    cx,
                ))
                .child(select(
                    "guide-sort",
                    sort,
                    Command::Sort,
                    browser.busy(),
                    cx,
                ));
            area = area.child(toolbar);
        }

        if browser.busy() {
            return area.child(blank(
                "books-solid",
                if browser.article.is_some() {
                    "Открываем руководство…"
                } else {
                    "Загружаем руководства…"
                },
            ));
        }
        if let Some(message) = browser.error {
            let body = column()
                .flex_1()
                .gap(px(14.))
                .justify_center()
                .items_center()
                .child(text(message, 15., 21., DIM).text_align(TextAlign::Center))
                .child(chip(
                    "history",
                    "Повторить",
                    Intent::Guide(Command::Retry),
                    cx,
                ));
            area = area.child(body);
        } else if let Some(guide) = browser.selected() {
            let body = (width - 16.).clamp(1., 708.);
            let size = (if width >= 580. { 18. } else { 17. }) + 2. * browser.font_step as f32;
            let before_scroll = f32::from(browser.text_scroll.offset().y);
            let mut reader = column()
                .flex_1()
                .w_full()
                .gap(px(13.))
                .px(px((width - body) * 0.5))
                .pb(px(12.))
                .id("guide-body")
                .overflow_y_scroll()
                .track_scroll(&browser.text_scroll)
                .on_scroll(cx.listener(move |panel, e: &ScrollEvent, _, cx| {
                    let delta = e.delta.pixel_delta(px(28.));
                    let y = if delta.y == px(0.) { delta.x } else { delta.y };
                    panel.reading.shift(f32::from(y), before_scroll);
                    cx.notify();
                }))
                .child(
                    text(guide.title.clone(), size + 6., size + 13., WHITE)
                        .font_weight(FontWeight::BOLD),
                );
            if !guide.author.is_empty() {
                reader = reader.child(
                    small(guide.author.clone())
                        .text_color(rgb(ACCENT))
                        .flex_none(),
                );
            }
            let scroll = browser.text_scroll.clone();
            reader = reader
                .child(div().h(px(1.)).w_full().bg(rgb(HOVER)).flex_none())
                .children(
                    browser
                        .paragraphs
                        .iter()
                        .enumerate()
                        .map(|(i, part)| paragraph(part, i, browser, body, size, cx)),
                );
            let max = f32::from(scroll.max_offset().y);
            let offset = -f32::from(scroll.offset().y);
            // The first layout, a resize or the progress footer can change what
            // is visible without a scroll event. Repaint once the bounds settle.
            let metrics = |s: &ScrollHandle| {
                (
                    s.children_count(),
                    s.bounds().size,
                    s.max_offset().y,
                    s.offset().y,
                )
            };
            let before = metrics(&scroll);
            area = area.on_children_prepainted(move |_, window, _| {
                if animating || metrics(&scroll) != before {
                    window.request_animation_frame();
                }
            });
            let footer = row()
                .flex_none()
                .h(px(31.))
                .gap(px(9.))
                .when(browser.headings.len() > 1, |r| {
                    r.child(control(
                        "guide-prev-chapter",
                        "←",
                        Command::Step(-1),
                        browser.chapter > 0,
                        cx,
                    ))
                    .child(
                        small(format!(
                            "{} / {}",
                            browser.chapter + 1,
                            browser.headings.len()
                        ))
                        .flex_none(),
                    )
                    .child(control(
                        "guide-next-chapter",
                        "→",
                        Command::Step(1),
                        browser.chapter + 1 < browser.headings.len(),
                        cx,
                    ))
                })
                .when(offset > 0., |r| {
                    r.child(button(
                        "guide-top",
                        row()
                            .h(px(30.))
                            .px(px(8.))
                            .gap(px(5.))
                            .child(icon("up", 13.))
                            .when(width >= 380., |d| d.child(small("В начало"))),
                        Intent::Guide(Command::Top),
                        cx,
                    ))
                })
                .when(max > 0., |r| {
                    let fraction = (offset / max).clamp(0., 1.);
                    r.child(div().flex_1().child(meter(fraction)))
                        .child(small(format!("{:.0}%", fraction * 100.)))
                });
            return area.child(reader).when(max > 0., |d| d.child(footer));
        } else if let Some(page) = &browser.page {
            if page.rows.is_empty() {
                let russian = browser.query.language == Language::Russian;
                let body = column()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .gap(px(12.))
                    .child(small(if russian {
                        "Нет руководств на русском"
                    } else {
                        "Пока нет руководств"
                    }))
                    .when(russian, |d| {
                        d.child(chip(
                            "books-solid",
                            "Показать все языки",
                            Intent::Guide(Command::Language),
                            cx,
                        ))
                    });
                area = area.child(body);
            } else {
                area = area.child(
                    column()
                        .flex_1()
                        .gap(px(8.))
                        .id("guide-index")
                        .overflow_y_scroll()
                        .track_scroll(&browser.list_scroll)
                        .children(
                            page.rows
                                .iter()
                                .enumerate()
                                .map(|(n, guide)| entry(guide, n == browser.cursor, cx)),
                        ),
                );
            }
        }
        if browser.article.is_none() {
            let page = browser.query.page;
            let mut footer = row()
                .flex_none()
                .h(px(32.))
                .gap(px(9.))
                .child(small("Esc   Назад").flex_1());
            if page == 0 && !browser.more() {
                return area.child(footer);
            }
            footer = footer.child(small(format!("Страница {}", page.saturating_add(1))));
            for (name, action, enabled) in [
                ("left", Command::Previous, page > 0),
                ("right", Command::Next, browser.more()),
            ] {
                let arrow = row()
                    .justify_center()
                    .w(px(37.))
                    .h(px(30.))
                    .child(icon(name, 16.));
                footer = if enabled {
                    footer.child(button(
                        name,
                        arrow.bg(rgb(SURFACE)),
                        Intent::Guide(action),
                        cx,
                    ))
                } else {
                    footer.child(arrow.opacity(0.32))
                };
            }
            area = area.child(footer);
        }
        area
    }
}
