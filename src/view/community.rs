use super::product_page::{lines, paragraph};
use super::*;
use crate::community::{Action as Go, Entry, Load, Tab};
use crate::guides::{Language, Sort};
mod workshop;

// Clamp only the final line so that GPUI displays an ellipsis for long titles.
fn card_title(text: &str, w: f32, size: f32, cx: &Cx) -> (Div, f32) {
    let mut face = gpui::font("Segoe UI");
    face.weight = MED;
    let mut wrapper = cx.text_system().line_wrapper(face, px(size));
    let first = wrapper
        .wrap_line(
            &[LineFragment::text(text)],
            px((w - 5.).max(32.)),
            IndentAdjustment::NoIndent,
        )
        .next()
        .map(|b| b.ix);
    let line = (size * 1.35).ceil();
    let title = |s: &str, y| label(0., y, w, s.to_owned(), size, MED, WHITE);
    if let Some(ix) = first.filter(|&ix| ix > 0 && ix < text.len() && text.is_char_boundary(ix)) {
        let (a, b) = text.split_at(ix);
        (
            rect(0., 0., w, line * 2.)
                .child(title(a.trim_end(), line * 0.5))
                .child(title(b.trim_start(), line * 1.5)),
            line * 2.,
        )
    } else {
        (title(text, line * 0.5), line)
    }
}

fn filter_pair(
    id: u32,
    key: &'static str,
    x: f32,
    y: f32,
    second: bool,
    options: [(&'static str, f32, Go); 2],
    cx: &mut Cx,
) -> Div {
    filter_group(
        key,
        x,
        y,
        usize::from(second),
        options.map(|(name, w, action)| (name, w, A::Community(id, action))),
        cx,
    )
    .0
}

fn filter_group<const N: usize>(
    key: &'static str,
    x: f32,
    y: f32,
    selected: usize,
    options: [(&'static str, f32, A); N],
    cx: &mut Cx,
) -> (Div, f32) {
    let width = options.iter().map(|(_, w, _)| w).sum::<f32>() + 8.;
    let mut group = rect(x, y, width, 40.).rounded(px(11.)).bg(rgb(PANEL));
    let mut left = 4.;
    for (n, (name, w, action)) in options.into_iter().enumerate() {
        let active = n == selected;
        let option = rect(left, 4., w, 32.)
            .rounded(px(8.))
            .when(active, |s| s.bg(rgb(0x424242)))
            .flex()
            .items_center()
            .justify_center()
            .child(font(name, 14., MED, if active { WHITE } else { SOFT }));
        group = group.child(
            click(format!("{key}-{n}"), option, action, cx)
                .hover(move |el| el.bg(rgb(if active { 0x484848 } else { HOVER }))),
        );
        left += w;
    }
    (group, width)
}

fn section_header(id: u32, name: &'static str, tab: Tab, w: f32, y: f32, cx: &mut Cx) -> Div {
    let more = rect(w - 88., 0., 88., 36.)
        .rounded(px(10.))
        .bg(rgb(HOVER))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .child(font("Все", 14., MED, WHITE))
        .child(icon("right", 16., SOFT));
    rect(0., y, w, 36.)
        .child(label(0., 18., w - 108., name, 22., BOLD, WHITE))
        .child(
            click(
                format!("hub-more-{name}"),
                more,
                A::Community(id, Go::Select(tab)),
                cx,
            )
            .hover(|el| el.bg(rgb(0x414141))),
        )
}

fn empty_results(y: f32, w: f32, text: &'static str) -> Div {
    panel(0., y, w, 82., 14.).child(label(16., 41., w - 32., text, 16., REG, SOFT).text_center())
}

fn pager(
    mut d: Div,
    id: u32,
    x: f32,
    y: f32,
    page: usize,
    more: bool,
    action: impl Fn(usize) -> Go,
    cx: &mut Cx,
) -> Div {
    if page > 0 {
        d = d.child(btn(
            "hub-prev",
            x,
            y,
            40.,
            38.,
            "",
            "left",
            A::Community(id, action(page - 1)),
            cx,
        ));
    } else {
        d = d.child(glyph(x + 11., y + 19., "left", 18., 0x656565));
    }
    if more && page < 999 {
        d = d.child(btn(
            "hub-next",
            x + 106.,
            y,
            40.,
            38.,
            "",
            "right",
            A::Community(id, action(page + 1)),
            cx,
        ));
    } else {
        d = d.child(glyph(x + 117., y + 19., "right", 18., 0x656565));
    }
    d.child(
        label(
            x + 43.,
            y + 18.,
            60.,
            (page + 1).to_string(),
            15.,
            MED,
            SOFT,
        )
        .text_center(),
    )
}

fn message(d: Div, id: u32, y: f32, w: f32, reason: &str, action: Go, cx: &mut Cx) -> (Div, f32) {
    let n = lines(reason, w - 174., 15., REG, cx).max(1);
    let height = (n as f32 * 22. + 36.).max(78.);
    (
        d.child(
            panel(0., y, w, height, 14.)
                .child(
                    paragraph(reason, w - 174., 15., 22., n, SOFT)
                        .top(px((height - n as f32 * 22.) * 0.5))
                        .left(px(19.)),
                )
                .child(btn(
                    format!("hub-retry-{y}"),
                    w - 132.,
                    (height - 38.) * 0.5,
                    114.,
                    38.,
                    "Повторить",
                    "",
                    A::Community(id, action),
                    cx,
                )),
        ),
        y + height + 14.,
    )
}

impl Launcher {
    pub(super) fn hub_page(&self, id: u32, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let mut d = rect(0., 0., w, h);
        let Some(i) = self.community_game(id) else {
            return (d, h);
        };
        let game = &self.games[i];
        let hub = &self.rt.community;
        let (bleed, pad) = (self.studio.inset[1], self.studio.pad);
        let full = w + pad * 2.;
        let top = if bleed > 0. { 22. } else { 38. };
        let small = w < 695.;
        let mut y = top + 151.;
        let hh = y + bleed + 83.;
        if self.scroll < hh {
            d = d.child(
                self.game_scene_with(ArtSource::Library, game, full, hh, 0., 1., self.scroll)
                    .child(fade(full, hh, 90., 0x121212df, 0x1212120a, 0.84))
                    .child(fade(full, hh, 0., 0x181818ff, 0x18181800, 0.6))
                    .left(px(-pad))
                    .top(px(-bleed)),
            );
        }
        let original = if small { 44. } else { 188. };
        d = d
            .child(btn("hub-back", 0., top, 42., 40., "", "back", A::Back, cx))
            .child(glyph(59., top + 20., "steam", 19., WHITE))
            .child(label(
                86.,
                top + 20.,
                w - 96. - original,
                "Сообщество",
                15.,
                MED,
                WHITE,
            ))
            .when(hub.tab != Tab::Workshop, |d| {
                d.child(btn(
                    "hub-original",
                    w - original,
                    top,
                    original,
                    40.,
                    if small {
                        ""
                    } else {
                        "Открыть оригинал"
                    },
                    "external",
                    A::Community(id, Go::Original(None)),
                    cx,
                ))
            })
            .child(label(
                0.,
                top + 100.,
                w,
                game.title.clone(),
                if small { 27. } else { 35. },
                BOLD,
                WHITE,
            ));
        let mut x = 0.;
        let controls = [
            ("Обзор", 80., Go::Select(Tab::Home)),
            ("Руководства", 134., Go::Select(Tab::Guides)),
            ("Обсуждения", 134., Go::Select(Tab::Topics)),
            ("Отзывы", 92., Go::Reviews),
            ("Мастерская", 126., Go::Select(Tab::Workshop)),
        ];
        for (n, (text, width, action)) in controls.into_iter().enumerate() {
            if matches!(action, Go::Select(Tab::Workshop)) && !hub.show_workshop() {
                continue;
            }
            if x + width > w {
                x = 0.;
                y += 45.;
            }
            d = d.child(chip(
                format!("hub-tab-{n}"),
                x,
                y,
                width,
                text,
                matches!(action, Go::Select(tab) if hub.tab == tab),
                A::Community(id, action),
                cx,
            ));
            x += width + 8.;
        }
        y += 66.;
        if hub.tab == Tab::Workshop {
            return self.workshop_grid(d, id, (w, h), y, cx);
        }
        let home = hub.tab == Tab::Home;
        if home {
            if let Some(item) = self.rt.news.get(&id).and_then(|v| v.first()) {
                let aw = if small { 122. } else { 200. };
                let ah = if small { 82. } else { 111. };
                let header = if item.date.is_empty() {
                    "Новости игры".to_owned()
                } else {
                    format!("Новости игры   ·   {}", item.date)
                };
                let photo = item
                    .image
                    .as_ref()
                    .map(|file| art::framed(img(file.clone()), aw, ah, 11.))
                    .unwrap_or_else(|| picture(game.library_art(Small), Small, aw, ah, 11.));
                let (title, th) =
                    card_title(&item.title, w - aw - 88., if small { 16. } else { 19. }, cx);
                let text_top = (ah + 24. - th - 25.) * 0.5;
                let card = panel(0., y, w, ah + 24., 17.)
                    .child(rect(12., 12., aw, ah).child(photo))
                    .child(label(
                        aw + 34.,
                        text_top + 9.,
                        w - aw - 88.,
                        header,
                        14.,
                        MED,
                        SOFT,
                    ))
                    .child(title.left(px(aw + 34.)).top(px(text_top + 25.)))
                    .child(glyph(w - 37., ah * 0.5 + 12., "right", 20., SOFT));
                d = d.child(
                    click("hub-news", card, A::Community(id, Go::News(0)), cx)
                        .hover(|s| s.bg(rgb(HOVER))),
                );
                y += ah + 57.;
            }
        }
        for (tab, name) in [(Tab::Guides, "Руководства"), (Tab::Topics, "Обсуждения")]
        {
            if !home && hub.tab != tab {
                continue;
            }
            let guides = tab == Tab::Guides;
            if home {
                d = d.child(section_header(id, name, tab, w, y, cx));
                y += 53.;
            } else if guides {
                d = d.child(filter_pair(
                    id,
                    "guide-language",
                    0.,
                    y,
                    hub.language == Language::All,
                    [
                        ("Русский", 92., Go::Guides(0, Language::Russian, hub.sort)),
                        ("Все языки", 106., Go::Guides(0, Language::All, hub.sort)),
                    ],
                    cx,
                ));
                let x = if w >= 436. {
                    222.
                } else {
                    y += 48.;
                    0.
                };
                d = d.child(filter_pair(
                    id,
                    "guide-sort",
                    x,
                    y,
                    hub.sort == Sort::Recent,
                    [
                        (
                            "Популярные",
                            123.,
                            Go::Guides(0, hub.language, Sort::Popular),
                        ),
                        ("Новые", 83., Go::Guides(0, hub.language, Sort::Recent)),
                    ],
                    cx,
                ));
                y += 60.;
            }
            let (page, more, count, err) = if guides {
                let list = hub.guides.data();
                (
                    hub.guide_page,
                    list.is_some_and(|v| v.more),
                    list.map(|v| v.rows.len()),
                    if let Load::Error(e) = hub.guides {
                        Some(e)
                    } else {
                        None
                    },
                )
            } else {
                let list = hub.topics.data();
                (
                    hub.topic_page,
                    list.is_some_and(|v| v.more),
                    list.map(|v| v.rows.len()),
                    if let Load::Error(e) = hub.topics {
                        Some(e)
                    } else {
                        None
                    },
                )
            };
            if let Some(reason) = err {
                (d, y) = message(d, id, y, w, reason, Go::Retry(tab), cx);
            } else if count == Some(0) {
                let text = if guides && hub.language == Language::Russian {
                    "Руководств на русском пока нет"
                } else if guides {
                    "Руководств пока нет"
                } else {
                    "Обсуждений пока нет"
                };
                d = d.child(empty_results(y, w, text));
                y += 96.;
            } else if let Some(batch) = hub.guides.data().filter(|_| guides) {
                let cols = if w >= 1120. && home {
                    3
                } else if w >= 780. {
                    2
                } else {
                    1
                };
                let gap = 14.;
                let cw = (w + gap) / cols as f32 - gap;
                let limit = if home {
                    if cols == 1 {
                        2
                    } else {
                        cols
                    }
                } else {
                    batch.rows.len()
                };
                let ch = if home { 114. } else { 132. };
                for (n, g) in batch.rows.iter().take(limit).enumerate() {
                    let yy = y + (n / cols) as f32 * (ch + gap);
                    if yy + ch < self.scroll - 60. || yy > self.scroll + h + 60. {
                        continue;
                    }
                    let side = if cw > 430. { ch - 30. } else { 74. };
                    let tx = side + 32.;
                    let text_w = cw - tx - 16.;
                    let placeholder = move || {
                        glyph(side * 0.5 - 12., side * 0.5, "library", 24., MUTED)
                            .into_any_element()
                    };
                    let icon = rect(15., (ch - side) * 0.5, side, side)
                        .rounded(px(10.))
                        .bg(rgb(EDGE))
                        .overflow_hidden();
                    let icon = if let Some(img) =
                        g.image.as_deref().and_then(|u| art::guide_cover(u, side))
                    {
                        icon.child(
                            img.id(("guide-preview", g.id as usize))
                                .with_loading(placeholder)
                                .with_fallback(placeholder),
                        )
                    } else {
                        icon.child(placeholder())
                    };
                    let (title, th) = card_title(&g.title, text_w, 17., cx);
                    let author = !g.author.is_empty();
                    let summary = !home && !g.summary.is_empty();
                    let meta_h = 25. * (author as u8 + summary as u8) as f32;
                    let top = (ch - th - meta_h) * 0.5;
                    let mut card = panel((n % cols) as f32 * (cw + gap), yy, cw, ch, 16.)
                        .child(icon)
                        .child(title.left(px(tx)).top(px(top)));
                    let mut meta = top + th + 15.;
                    if author {
                        card =
                            card.child(label(tx, meta, text_w, g.author.clone(), 14., REG, SOFT));
                        meta += 25.;
                    }
                    if summary {
                        card =
                            card.child(label(tx, meta, text_w, g.summary.clone(), 14., REG, MUTED));
                    }
                    d = d.child(
                        click(
                            format!("guide-{}", g.id),
                            card,
                            A::Community(id, Go::Read(Entry::Guide(g.id))),
                            cx,
                        )
                        .hover(|s| s.bg(rgb(HOVER))),
                    );
                }
                y += batch.rows.len().min(limit).div_ceil(cols) as f32 * (ch + gap);
            } else if let Some(batch) = hub.topics.data().filter(|_| !guides) {
                for t in batch.rows.iter().take(if home { 3 } else { usize::MAX }) {
                    if y + 84. > self.scroll && y < h + self.scroll + 20. {
                        let meta = [t.author.as_str(), t.date.as_str()]
                            .into_iter()
                            .filter(|a| !a.is_empty())
                            .collect::<Vec<_>>()
                            .join("   ·   ");
                        let replies = if small {
                            t.replies.to_string()
                        } else {
                            format!("Ответов   {}", t.replies)
                        };
                        let badge = if small { 58. } else { 132. };
                        let card = panel(0., y, w, 78., 14.)
                            .child(label(
                                20.,
                                26.,
                                w - badge - 68.,
                                t.title.clone(),
                                17.,
                                MED,
                                WHITE,
                            ))
                            .child(label(20., 52., w - badge - 68., meta, 14., REG, SOFT))
                            .child(
                                label(w - badge - 40., 39., badge, replies, 14., MED, SOFT)
                                    .text_right(),
                            )
                            .child(glyph(w - 30., 39., "right", 16., MUTED));
                        d = d.child(
                            click(
                                format!("topic-{}-{}", t.forum, t.id),
                                card,
                                A::Community(id, Go::Read(Entry::Topic(t.forum, t.id))),
                                cx,
                            )
                            .hover(|s| s.bg(rgb(HOVER))),
                        );
                    }
                    y += 88.;
                }
            } else {
                let n = if home { 2 } else { 4 };
                d = d.child(self.loading_rows(0., y, w, n));
                y += n as f32 * 84.;
            }
            if !home && (more || page > 0) {
                d = pager(
                    d,
                    id,
                    (w - 146.) * 0.5,
                    y + 7.,
                    page,
                    more,
                    |n| {
                        if guides {
                            Go::Guides(n, hub.language, hub.sort)
                        } else {
                            Go::Topics(n)
                        }
                    },
                    cx,
                );
                y += 52.;
            }
            y += 20.;
        }
        if home && hub.workshop.data().is_some_and(|b| !b.rows.is_empty()) {
            return self.workshop_grid(d, id, (w, h), y, cx);
        }
        (d, y + 32.)
    }

    pub(super) fn contribution_page(&self, id: u32, width: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let w = width.min(920.);
        let top = if self.rt.prefs.top_nav { 26. } else { 42. };
        let mut d = rect((width - w) * 0.5, 0., w, h);
        let Some(i) = self.community_game(id) else {
            return (d, h);
        };
        let doc = &self.rt.community.doc;
        let Some(entry) = doc.entry else {
            return (d, h);
        };
        if let Entry::Workshop(key) = entry {
            return self.workshop_details(id, i, key, width, h, cx);
        }
        let topic = matches!(entry, Entry::Topic(..));
        let orig = if w < 610. { 42. } else { 190. };
        d = d
            .child(btn(
                "reader-back",
                0.,
                top,
                42.,
                42.,
                "",
                "back",
                A::Back,
                cx,
            ))
            .child(label(
                60.,
                top + 9.,
                w - orig - 72.,
                self.games[i].title.clone(),
                17.,
                MED,
                WHITE,
            ))
            .child(label(
                60.,
                top + 33.,
                w - orig - 72.,
                if topic {
                    "Обсуждение"
                } else {
                    "Руководство"
                },
                14.,
                REG,
                SOFT,
            ))
            .child(btn(
                "community-source",
                w - orig,
                top,
                orig,
                42.,
                if orig > 42. {
                    "Открыть оригинал"
                } else {
                    ""
                },
                "external",
                A::Community(id, Go::Original(Some(entry))),
                cx,
            ));
        let size = if w < 700. { 26. } else { 33. };
        let n = lines(&doc.headline, w, size, BOLD, cx).max(1);
        let mut y = top + 79.;
        d = d.child(
            paragraph(&doc.headline, w, size, size + 10., n, WHITE)
                .font_weight(BOLD)
                .top(px(y)),
        );
        y += n as f32 * (size + 10.) + 7.;
        if !topic && !doc.author.is_empty() {
            d = d.child(label(0., y + 10., w, doc.author.clone(), 16., MED, SOFT));
            y += 30.;
        }
        d = d.child(rect(0., y + 15., w, 1.).bg(rgb(EDGE)));
        y += 39.;
        match &doc.body {
            Load::Idle | Load::Waiting(_) => {
                d = d.child(self.loading_rows(0., y, w, 4));
                y += 336.;
            }
            Load::Error(reason) => {
                (d, y) = message(d, id, y, w, reason, Go::RetryEntry(entry), cx);
            }
            Load::Ready(body) => {
                (d, y) = super::article::reader_text(
                    d,
                    (0., y, w),
                    (self.scroll, h),
                    w < 700.,
                    &body.text,
                    &mut doc.lines.borrow_mut(),
                    cx,
                );
                if topic && (doc.page > 0 || body.more) {
                    d = pager(
                        d,
                        id,
                        (w - 146.) * 0.5,
                        y + 13.,
                        doc.page,
                        body.more,
                        |n| Go::Replies(entry, n),
                        cx,
                    );
                    y += 65.;
                }
            }
        }
        (d, y + 60.)
    }
}
