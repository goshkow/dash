use super::*;

pub(super) fn spec_rows(input: &str) -> Vec<(String, String)> {
    // appdetails supplies HTML lists. Older / generic providers return a single
    // flattened string, so only split known hardware labels at word boundaries.
    let mut text = input.trim().to_owned();
    if !text.contains('\n') {
        for key in [
            "ОС",
            "OS",
            "Процессор",
            "Processor",
            "Оперативная память",
            "Memory",
            "Видеокарта",
            "Graphics",
            "DirectX",
            "Сеть",
            "Network",
            "Место на диске",
            "Storage",
            "Звуковая карта",
            "Sound Card",
            "Поддержка VR",
            "VR Support",
            "Дополнительно",
            "Additional Notes",
        ] {
            text = text.replace(&format!(" {key}:"), &format!("\n{key}:"));
        }
    }
    text.lines()
        .filter_map(|row| {
            let row = row.trim().trim_start_matches(['•', ' ']);
            if row.is_empty() {
                return None;
            }
            let (k, v) = row
                .split_once(':')
                .filter(|(k, _)| k.chars().count() <= 27)
                .unwrap_or(("", row));
            let v = v.trim();
            if v.is_empty() {
                return None;
            }
            Some((k.trim().to_owned(), v.to_owned()))
        })
        .collect()
}

fn hardware_title(key: &str) -> (&'static str, &str) {
    match key {
        "ОС" | "OS" => ("local", "Система"),
        "Процессор" | "Processor" => ("grid", "Процессор"),
        "Оперативная память" | "Memory" => ("list", "Память"),
        "Graphics" | "Видеокарта" => ("expand", "Видеокарта"),
        "Место на диске" | "Storage" => ("disk", "На диске"),
        "Сеть" | "Network" => ("people", "Сеть"),
        "Sound Card" | "Звуковая карта" => ("volume", "Звук"),
        _ => ("info", key),
    }
}

type SpecRows = Vec<(String, String)>;

fn requirement_groups(data: &Details) -> [SpecRows; 3] {
    let mut minimum = spec_rows(&data.minimum);
    let mut recommended = spec_rows(&data.recommended);
    for rows in [&mut minimum, &mut recommended] {
        rows.retain(|(k, v)| {
            !k.is_empty()
                || !matches!(
                    v.as_str(),
                    "Минимальные" | "Рекомендуемые" | "Minimum" | "Recommended"
                )
        });
    }
    // Both the label and the full value must match. A note or model suffix
    // can change the requirement even when the component name is the same.
    let mut shared = vec![];
    minimum.retain(|row| {
        let Some(index) = recommended.iter().position(|other| other == row) else {
            return true;
        };
        shared.push(recommended.remove(index));
        false
    });
    [minimum, recommended, shared]
}

// Publishers sometimes include several pages of account or licence terms
// in a single list item. Do not stretch both hardware columns to that height.
fn take_notes(groups: &mut [SpecRows; 3]) -> SpecRows {
    let mut notes = Vec::new();
    for (group, title) in
        groups
            .iter_mut()
            .zip(["Минимальные", "Рекомендуемые", "Обе конфигурации"])
    {
        for (key, value) in std::mem::take(group) {
            if value.chars().nth(300).is_some() {
                let heading = if key.is_empty() {
                    title.to_owned()
                } else {
                    format!("{title} · {key}")
                };
                notes.push((heading, value));
            } else {
                group.push((key, value))
            }
        }
    }
    notes
}

pub(super) fn requirements(
    data: &Details,
    provider: Store,
    w: f32,
    studio: &studio::Studio,
    cx: &mut Cx,
) -> (Div, f32) {
    let mut groups = requirement_groups(data);
    let notes = take_notes(&mut groups);
    let [minimum, recommended, shared] = groups;
    if minimum.is_empty() && recommended.is_empty() && shared.is_empty() && notes.is_empty() {
        return (div(), 0.);
    }
    let mut d = rect(0., 0., w, 0.)
        .debug_selector(|| "product-requirements".into())
        .child(label(
            0.,
            15.,
            w - 134.,
            "Системные требования",
            if w < 448. { 18. } else { 22. },
            BOLD,
            WHITE,
        ))
        .child(
            label(w - 118., 15., 118., provider.label(), 15., MED, SOFT)
                .text_align(TextAlign::Right),
        );
    let split = w >= 850. && !minimum.is_empty() && !recommended.is_empty();
    let mut y = 48.;
    let mut left = None;
    for (index, (title, rows)) in [
        ("Минимальные", minimum),
        ("Рекомендуемые", recommended),
        ("Для обеих конфигураций", shared),
    ]
    .into_iter()
    .enumerate()
    {
        if rows.is_empty() {
            continue;
        }
        let paired = split && index < 2;
        let width = if paired { (w - GAP) * 0.5 } else { w };
        let x = if paired && index == 1 {
            width + GAP
        } else {
            0.
        };
        let mut card = panel(x, y, width, 0., CORNER)
            .child(
                rect(0., 0., width - 2., 54.)
                    .rounded_t(px(CORNER - 1.))
                    .bg(rgba(if index == 1 { 0x8ac6ff12 } else { 0xffffff07 })),
            )
            .child(label(19., 27., width - 47., title, 17., BOLD, WHITE));
        let mut top = 54.;
        for (index, (k, v)) in rows.iter().enumerate() {
            let (glyph_key, key) = hardware_title(k);
            let name_w = if width < 515. { 129. } else { 161. };
            let split = key.is_empty() || key.chars().count() > 15 || width < 385.;
            let offset = if split { 19. } else { name_w + 18. };
            let body_w = width - offset - 18.;
            let count = lines(v, body_w, 15., REG, cx).max(1);
            let tx = if split && !key.is_empty() { 26. } else { 0. };
            if index > 0 {
                card = card.child(rect(18., top, width - 36., 1.).bg(rgba(0xffffff12)));
            }
            if !key.is_empty() {
                card = card
                    .child(glyph(18., top + 23., glyph_key, 15., MUTED))
                    .child(label(
                        43.,
                        top + 23.,
                        if split { width - 64. } else { offset - 47. },
                        key.to_owned(),
                        14.,
                        MED,
                        SOFT,
                    ));
            }
            card = card.child(
                paragraph(
                    v,
                    body_w,
                    15.,
                    22.,
                    count,
                    if key.is_empty() { SOFT } else { BRIGHT },
                )
                .top(px(top + 12. + tx))
                .left(px(offset)),
            );
            top += 24. + 22. * count as f32 + tx;
        }
        if paired && index == 0 {
            left = Some((card, top));
            continue;
        }
        if let Some((first, height)) = left.take() {
            top = top.max(height);
            d = d.child(first.h(px(top)));
        }
        d = d.child(card.h(px(top)));
        y += top + 14.;
    }
    if !notes.is_empty() {
        let expanded = studio.requirement_notes;
        let t = motion::smooth(studio.requirement_reveal);
        let mut section = panel(0., y, w, 0., CORNER).overflow_hidden().child(
            rect(0., 0., w, 56.)
                .rounded(px(CORNER))
                .child(glyph(18., 28., "info", 18., MUTED))
                .child(label(
                    48.,
                    28.,
                    w - 230.,
                    "Условия и примечания",
                    16.,
                    MED,
                    WHITE,
                ))
                .child(
                    label(
                        w - 178.,
                        28.,
                        130.,
                        if expanded {
                            "Свернуть"
                        } else {
                            "Показать полностью"
                        },
                        13.,
                        MED,
                        LINK,
                    )
                    .text_align(TextAlign::Right),
                )
                .child(glyph(
                    w - 33.,
                    28.,
                    if expanded { "up" } else { "down" },
                    16.,
                    MUTED,
                ))
                .id("requirement-notes")
                .cursor_pointer()
                .hover(|s| s.bg(rgb(HOVER)))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.studio.requirement_notes = !expanded;
                    cx.notify();
                })),
        );
        let mut height = 56.;
        if t > 0. {
            let mut body = rect(0., 56., w, 0.).opacity(t);
            let mut pos = 0.;
            for (heading, value) in notes {
                let n = lines(&value, w - 40., 15., REG, cx).max(1);
                body = body
                    .child(rect(20., pos, w - 40., 1.).bg(rgba(0xffffff1a)))
                    .child(label(20., pos + 25., w - 40., heading, 14., MED, SOFT))
                    .child(
                        paragraph(&value, w - 40., 15., 23., n, BRIGHT)
                            .left(px(20.))
                            .top(px(pos + 45.)),
                    );
                pos += 65. + 23. * n as f32;
            }
            height += pos * t;
            section = section.child(body.h(px(pos)));
        }
        d = d.child(section.h(px(height)));
        y += height + 14.;
    }
    (d.h(px(y - 14.)), y + 16.)
}

#[core::prelude::v1::test]
fn lengthy_requirements_do_not_pad_hardware_columns_or_lose_their_source() {
    let notice = "Условие установки. ".repeat(128);
    let hardware = ("ОС".to_owned(), "Windows".to_owned());
    let mut groups = [
        vec![hardware.clone(), ("Дополнительно".into(), notice.clone())],
        vec![],
        vec![],
    ];
    let notes = take_notes(&mut groups);
    assert_eq!(groups[0], vec![hardware]);
    assert_eq!(notes, vec![("Минимальные · Дополнительно".into(), notice)]);
}

fn feature_icon(text: &str) -> &'static str {
    let t = text.to_lowercase();
    for (pattern, icon) in [
        ("достижен", "trophy"),
        ("одного", "person"),
        ("игрок", "people"),
        ("кооперат", "people"),
        ("геймпад", "game"),
        ("контроллер", "game"),
        ("cloud", "cloud"),
        ("покупк", "bag"),
        ("сетев", "people"),
        ("семейн", "people"),
        ("экран", "expand"),
        ("мастерск", "gear"),
        ("карто", "grid"),
    ] {
        if t.contains(pattern) {
            return icon;
        }
    }
    "check"
}

impl Launcher {
    pub(super) fn feature_panel(
        &self,
        data: &Details,
        tags: &[&str],
        w: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let mut panel = panel(0., 0., w, 0., CORNER);
        let mut y = 0.;
        let more = self.studio.product_features;
        if !data.features.is_empty() {
            panel = panel.child(label(18., 27., w - 36., "Возможности", 17., BOLD, WHITE));
            y += 46.;
            for feature in data.features.iter().take(if more { 64 } else { 5 }) {
                let n = lines(feature, w - 68., 14., MED, cx).max(1);
                panel = panel
                    .child(glyph(18., y + 17., feature_icon(feature), 16., MUTED))
                    .child(
                        paragraph(feature, w - 68., 14., 20., n, BRIGHT)
                            .font_weight(MED)
                            .top(px(y + 7.))
                            .left(px(48.)),
                    );
                y += 14. + n as f32 * 20.;
            }
            if data.features.len() > 5 {
                panel = panel.child(
                    rect(18., y + 6., w - 36., 31.)
                        .id("expand-features")
                        .cursor_pointer()
                        .child(label(
                            0.,
                            15.,
                            w - 38.,
                            if more {
                                "Свернуть".to_owned()
                            } else {
                                format!("Все возможности ({})", data.features.len())
                            },
                            14.,
                            MED,
                            LINK,
                        ))
                        .hover(|a| a.opacity(0.7))
                        .on_click(cx.listener(move |a, _, _, cx| {
                            a.studio.product_features = !more;
                            cx.notify();
                        })),
                );
                y += 38.;
            }
            y += 14.;
        }
        if !tags.is_empty() {
            if y > 0. {
                panel = panel.child(rect(18., y, w - 36., 1.).bg(rgb(EDGE)));
            }
            panel = panel.child(label(
                18.,
                y + 25.,
                w - 36.,
                "Жанры и метки",
                16.,
                BOLD,
                WHITE,
            ));
            y += 48.;
            let mut x = 18.;
            for &tag in tags {
                let tw = chip_width(tag, w - 36., cx);
                if x + tw > w - 17. {
                    x = 18.;
                    y += 34.;
                }
                panel = panel.child(
                    rect(x, y, tw, 28.)
                        .rounded(px(7.))
                        .bg(rgba(0x9acfff14))
                        .child(
                            label(7., 14., tw - 14., tag.to_owned(), 13., MED, 0xbcd8ef)
                                .text_align(TextAlign::Center),
                        ),
                );
                x += tw + 6.;
            }
            y += 46.;
        }
        (panel.h(px(y)), y)
    }

    pub(super) fn product_stories(
        &self,
        steam: u32,
        w: f32,
        viewport: (f32, f32),
        cx: &mut Cx,
    ) -> (Div, f32) {
        let Some(items) = self
            .rt
            .news
            .get(&steam)
            .filter(|v| steam > 0 && !v.is_empty())
        else {
            return (div(), 0.);
        };
        let count = if w < 525. { 1 } else { items.len().min(2) };
        let width = (w + 14.) / count as f32 - 14.;
        let first = self.studio.product_news.min(items.len() - count);
        let height = (width * 0.49).min(225.);
        let h = height + 158.;
        let extent = h + 26.;
        let mut d = rect(0., 0., w, h);
        if viewport.0 > h + 40. || viewport.0 + viewport.1 < -40. {
            return (d, extent);
        }
        d = d.child(label(
            0.,
            18.,
            w - 85.,
            if w < 552. {
                "События"
            } else {
                "События и объявления"
            },
            21.,
            BOLD,
            WHITE,
        ));
        if items.len() > count {
            for (id, x, g, next) in [
                (
                    "events-prev",
                    w - 77.,
                    "left",
                    if first == 0 {
                        items.len() - count
                    } else {
                        first - 1
                    },
                ),
                (
                    "events-next",
                    w - 34.,
                    "right",
                    if first + count == items.len() {
                        0
                    } else {
                        first + 1
                    },
                ),
            ] {
                d = d.child(
                    rect(x, 1., 34., 34.)
                        .rounded_full()
                        .bg(rgb(HOVER))
                        .child(glyph(9., 17., g, 16., WHITE))
                        .id(id)
                        .cursor_pointer()
                        .hover(|b| b.bg(rgb(0x484848)))
                        .on_click(cx.listener(move |a, _, _, cx| {
                            a.studio.product_news = next;
                            cx.notify();
                        })),
                );
            }
        }
        for (n, item) in items.iter().enumerate().skip(first).take(count) {
            let mut card = rect(
                (n - first) as f32 * (width + 14.),
                52.,
                width,
                height + 106.,
            )
            .rounded(px(CORNER))
            .bg(rgb(PANEL))
            .overflow_hidden();
            card = if let Some(file) = &item.image {
                let key = art::register(
                    format!("event-{steam}-{}", item.timestamp),
                    [None, Some(file.clone()), None],
                );
                card.child(skeleton::asset_tile(
                    key,
                    Feature,
                    width,
                    height,
                    skeleton::top_corners(CORNER),
                    self.motion,
                    false,
                ))
            } else {
                let mut cover =
                    fade(width, height, 119., 0x384459ff, 0x1e252eff, 1.).rounded_t(px(CORNER));
                if let Some(game) = self
                    .games
                    .iter()
                    .find(|g| g.steam == steam && g.key != "custom")
                {
                    cover = cover.child(
                        picture(game.key, Hero, width, height, 0.)
                            .rounded_t(px(CORNER))
                            .opacity(0.56),
                    );
                }
                card.child(cover.child(glyph(
                    width * 0.5 - 20.,
                    height * 0.5,
                    "calendar",
                    40.,
                    0xcadcf8,
                )))
            };
            card = card
                .child(
                    paragraph(&item.title, width - 32., 16., 22., 2, WHITE)
                        .font_weight(BOLD)
                        .top(px(height + 13.))
                        .left(px(16.)),
                )
                .child(label(
                    16.,
                    height + 79.,
                    width - 62.,
                    item.date.clone(),
                    14.,
                    MED,
                    MUTED,
                ))
                .child(glyph(width - 32., height + 79., "right", 16., SOFT))
                .child(
                    rect(0., 0., width, height + 106.)
                        .rounded(px(CORNER))
                        .border_1()
                        .border_color(rgb(0x303030)),
                );
            d = d.child(
                article_click(
                    format!("product-story-{n}"),
                    card,
                    A::Ui(Cmd::External(Route::Article(steam, n))),
                    cx,
                    width,
                    height,
                )
                .hover(|a| a.bg(rgb(HOVER))),
            );
        }
        (d, extent)
    }
}

#[core::prelude::v1::test]
fn separates_specs_without_fragmenting_model_names() {
    let rows=spec_rows("Минимальные: ОС: Windows 10 Процессор: Intel Core i5-6400 или Ryzen 5 Видеокарта: AMD Radeon RX 5600 XT DirectX: 12");
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows[1],
        ("Процессор".into(), "Intel Core i5-6400 или Ryzen 5".into())
    );
}

#[core::prelude::v1::test]
fn shared_requirements_match_the_entire_row_and_keep_one_sided_data() {
    let mut data = Details {
        minimum: "OS: Windows 10\nStorage: 80 GB\nGraphics: RX 570".into(),
        recommended: "OS: Windows 11\nStorage: 80 GB\nGraphics: RX 570 XT".into(),
        ..Default::default()
    };
    let [minimum, recommended, shared] = requirement_groups(&data);
    assert_eq!(minimum.len(), 2);
    assert_eq!(recommended.len(), 2);
    assert_eq!(shared, [("Storage".to_owned(), "80 GB".to_owned())]);
    data.minimum.clone_from(&data.recommended);
    let [minimum, recommended, shared] = requirement_groups(&data);
    assert!(minimum.is_empty() && recommended.is_empty());
    assert_eq!(shared.len(), 3);
    data.minimum.clear();
    let [minimum, recommended, shared] = requirement_groups(&data);
    assert!(minimum.is_empty() && shared.is_empty());
    assert_eq!(recommended.len(), 3);
}
