use super::*;
use crate::view::awards as desktop;

struct Frame {
    s: f32,
    width: f32,
    top: f32,
    left: f32,
    right: f32,
    hints: Hints,
    ticket: u64,
}

impl Frame {
    fn new(l: Layout, hints: Hints, ticket: u64) -> Self {
        let s = l.scale.min(l.h / 780.).min(l.w / 1330.);
        let width = l.w - l.pad * 2.;
        let left = width * 0.48;
        Self {
            s,
            width,
            left,
            top: (l.h - 540. * s) * 0.5,
            right: width - left - 76. * s,
            hints,
            ticket,
        }
    }

    fn button(&self, key: Pad, node: Div, cx: &mut Cx) -> Button {
        control(
            format!("tv-award-{}-{key:?}", self.ticket),
            node,
            Press::Award(self.ticket, AwardPress::Button(key)),
            cx,
        )
    }

    fn key(&self, key: Pad, cx: &mut Cx) -> Button {
        self.button(key, cap(key, self.hints, self.s, false), cx)
    }
}

fn title(a: &Award) -> &str {
    if desktop::secret(a) {
        "Скрытое достижение"
    } else {
        a.name.trim()
    }
}

fn description(a: &Award) -> &str {
    if desktop::secret(a) {
        "Условия появятся после открытия"
    } else {
        a.description.trim()
    }
}

fn paragraph(value: &str, size: f32, weight: FontWeight, color: u32) -> Div {
    div()
        .w_full()
        .flex_none()
        .text_size(px(size))
        .font_weight(weight)
        .line_height(px((size * 1.33).ceil()))
        .text_color(rgb(color))
        .child(display_text(value.to_owned()))
}

// Epic images come exclusively from the validated feed. Never fall back
// to the Steam icon path or bundled Steam fixtures on a merged tile.
fn badge_image(a: &Award, side: f32, epic: bool, sample: Option<usize>) -> Option<Img> {
    if desktop::secret(a) {
        None
    } else if epic {
        a.remote
            .as_deref()
            .and_then(|url| art::epic_badge(url, side))
    } else if let Some(n) = sample.filter(|&n| n < 8) {
        Some(img(format!("arc/badge{n}.jpg")))
    } else {
        a.image.as_ref().map(|path| img(path.clone()))
    }
}

pub(super) fn badge(a: &Award, side: f32, epic: bool, sample: Option<usize>) -> Div {
    let hidden = desktop::secret(a);
    let r = side * 0.17;
    let tile = row()
        .size(px(side))
        .flex_none()
        .justify_center()
        .rounded(px(r))
        .overflow_hidden()
        .bg(rgb(0x303743));
    if hidden {
        return tile.child(icon("lock", side * 0.41, SILVER));
    }
    let tile = tile.when(!a.earned, |v| v.opacity(0.7));
    if let Some(image) = badge_image(a, side, epic, sample) {
        tile.child(art::framed(image, side, side, r))
    } else {
        tile.child(icon(
            "trophy",
            side * 0.48,
            if a.earned { ICE } else { SILVER },
        ))
    }
}

fn tabs(f: &Frame, b: &AwardBrowser, cx: &mut Cx) -> Div {
    let s = f.s;
    let mut bar = rect(0., 112. * s, f.left, 40. * s)
        .flex()
        .items_center()
        .justify_between()
        .child(f.key(Pad::LB, cx));
    for (group, name) in ["Все", "Открытые", "Закрытые"].into_iter().enumerate()
    {
        let focus = group == b.filter;
        let tab = row()
            .gap(px(8. * s))
            .h(px(39. * s))
            .px(px(13. * s))
            .rounded_full()
            .when(focus, |r| r.bg(rgba(0xffffff21)))
            .child(font(name, 17. * s, MED, if focus { WHITE } else { SILVER }))
            .child(font(
                b.counts[group].to_string(),
                16. * s,
                MED,
                if focus { ICE } else { MUTED },
            ));
        bar = bar.child(control(
            format!("tv-award-filter-{}-{group}", b.ticket),
            tab,
            Press::Award(b.ticket, AwardPress::Filter(group)),
            cx,
        ));
    }
    bar.child(f.key(Pad::RB, cx))
}

fn summary(app: &Launcher, f: &Frame, b: &AwardBrowser, pending: bool, error: bool) -> Div {
    let s = f.s;
    let known = desktop::progress(app.active_trophies(b.game), b.counts[1], b.counts[0]);
    let mut area = rect(0., 0., f.left, 96. * s).child(label(
        0.,
        20. * s,
        f.left,
        app.games[b.game].title.clone(),
        32. * s,
        BOLD,
        WHITE,
    ));
    let note = if pending {
        "Обновление…".into()
    } else if error && b.counts[0] != 0 {
        "Не удалось обновить".into()
    } else if let Some((_, total)) = known.filter(|&(_, total)| total as usize > b.counts[0]) {
        format!("Описаний {} из {total}", b.counts[0])
    } else {
        String::new()
    };
    if let Some((earned, total)) = known {
        let fraction = earned as f32 / total as f32;
        let text = format!("Открыто {earned} из {total}");
        let (text, progress) = if !note.is_empty() {
            (text, note)
        } else {
            let percent = 100 * earned as u64 / total as u64;
            match b.epic().then(|| app.epic_xp_total(b.game)).flatten() {
                Some((xp, max)) => (
                    format!("{text}   ·   {percent}%"),
                    format!("{xp} / {max} XP"),
                ),
                None => (text, format!("{percent}%")),
            }
        };
        area = area
            .child(label(0., 61. * s, f.left * 0.60, text, 19. * s, MED, WHITE))
            .child(
                rect(0., 86. * s, f.left, 6. * s)
                    .rounded_full()
                    .bg(rgba(0xffffff28))
                    .child(
                        rect(0., 0., f.left * fraction, 6. * s)
                            .rounded_full()
                            .bg(rgb(ICE)),
                    ),
            )
            .child(
                label(
                    f.left * 0.60,
                    61. * s,
                    f.left * 0.40,
                    progress,
                    17. * s,
                    MED,
                    ICE,
                )
                .text_align(TextAlign::Right),
            );
    } else if pending {
        area = area.child(label(
            0.,
            61. * s,
            f.left,
            "Загружаем достижения…",
            19. * s,
            REG,
            SILVER,
        ));
    }
    area
}

fn footer(f: &Frame, b: &AwardBrowser, y: f32, cx: &mut Cx) -> Div {
    let s = f.s;
    let reading = b.reader.is_some();
    let mut nav = row().gap(px(12. * s));
    if b.paged() && !reading
        || b.reader
            .as_ref()
            .is_some_and(|r| f32::from(r.max_offset().y) > 0.)
    {
        nav = nav
            .child(f.key(Pad::LT, cx))
            .child(f.key(Pad::RT, cx))
            .child(font("По страницам", 17. * s, MED, SILVER));
    }
    let mut actions = row().gap(px(32. * s));
    if !reading && b.selected().is_some() {
        actions =
            actions.child(f.button(Pad::A, hint_node(Pad::A, "Подробнее", f.hints, s, true), cx));
    }
    actions = actions.child(f.button(
        Pad::B,
        hint_node(
            Pad::B,
            if reading {
                "К списку"
            } else {
                "Назад"
            },
            f.hints,
            s,
            false,
        ),
        cx,
    ));
    rect(0., y, f.width, 56. * s)
        .flex()
        .items_center()
        .justify_between()
        .child(nav)
        .child(actions)
}

impl Launcher {
    fn award_list(&self, f: &Frame, b: &AwardBrowser, cx: &mut Cx) -> Div {
        let s = f.s;
        let g = &self.games[b.game];
        let pending = self.active_awards_pending(b.game);
        let awards = self.active_awards(b.game);
        let error = self.active_awards_error(b.game);
        let mut list =
            rect(0., 0., f.left, 540. * s).child(summary(self, f, b, pending, error.is_some()));
        if !awards.is_empty() {
            list = list.child(tabs(f, b, cx));
        }
        if b.rows.is_empty() {
            let message = match b.filter {
                _ if awards.is_empty() && pending => return list,
                _ if awards.is_empty() => error.unwrap_or("Подробные данные пока недоступны"),
                1 => "Пока нет открытых достижений",
                2 => "Нет закрытых достижений",
                _ => "Подробные данные пока недоступны",
            };
            return list.child(rect(0., 200. * s, f.left, 220. * s).child(paragraph(
                message,
                22. * s,
                MED,
                SILVER,
            )));
        }
        for (row_no, &n) in b.visible().iter().enumerate() {
            let a = &awards[n];
            let focus = b.selected() == Some(n);
            let y = (170. + row_no as f32 * 76.) * s;
            let w = f.left;
            let inset = if focus { 4. * s * b.progress } else { 0. };
            let tile = rect(-inset, y, w + inset * 2., 68. * s)
                .rounded(px(14. * s))
                .bg(if focus {
                    rgba(0xf6faffff)
                } else {
                    rgba(0xffffff0e)
                })
                .child(rect(11. * s, 9. * s, 50. * s, 50. * s).child(badge(
                    a,
                    50. * s,
                    b.epic(),
                    (self.demo && g.key == "arc").then_some(n),
                )))
                .child(label(
                    78. * s,
                    34. * s,
                    w - 136. * s,
                    title(a).to_owned(),
                    20. * s,
                    MED,
                    if focus { NIGHT } else { WHITE },
                ))
                .child(glyph(
                    w - 40. * s,
                    34. * s,
                    if a.earned { "check" } else { "lock" },
                    19. * s,
                    match (focus, a.earned) {
                        (true, true) => 0x187852,
                        (true, _) => 0x414955,
                        (_, true) => GREEN,
                        _ => MUTED,
                    },
                ));
            list = list.child(control(
                format!("tv-award-row-{}-{n}", b.ticket),
                tile,
                Press::Award(b.ticket, AwardPress::Pick(n)),
                cx,
            ));
        }
        list
    }

    fn award_focus(&self, f: &Frame, b: &AwardBrowser, n: usize, cx: &mut Cx) -> Div {
        let s = f.s;
        let g = &self.games[b.game];
        let a = &self.active_awards(b.game)[n];
        let sample = (self.demo && g.key == "arc").then_some(n);
        let mut info = row().gap(px(10. * s)).flex_none();
        let color = if a.earned { GREEN } else { SILVER };
        info = info
            .child(icon(
                if a.earned { "check" } else { "lock" },
                18. * s,
                color,
            ))
            .child(font(
                if a.earned {
                    "Открыто"
                } else {
                    "Закрыто"
                },
                18. * s,
                MED,
                color,
            ));
        let time = self
            .active_award_time(b.game, n)
            .and_then(desktop::unlocked);
        if let Some(time) = time {
            info = info.child(font(time, 17. * s, REG, SILVER));
        }
        let xp = b.epic().then(|| self.epic_xp(b.game, n)).flatten();
        let rarity = match (xp, a.percent.and_then(desktop::rarity)) {
            (Some(xp), Some(r)) => Some(format!("{xp} XP   ·   {r}")),
            (Some(xp), None) => Some(format!("{xp} XP")),
            (None, other) => other,
        }
        .map(|r| font(r, 18. * s, MED, ICE).flex_none());
        let dy = (1. - b.progress) * s * 10.;
        let desc = description(a);
        if let Some(reader) = &b.reader {
            let side = 252. * s;
            let x = f.width * 0.35;
            let body = rect(x, 58. * s + dy, f.width - x, 424. * s)
                .flex()
                .flex_col()
                .gap(px(22. * s))
                .id(ElementId::Name(
                    format!("tv-award-reader-{}", b.ticket).into(),
                ))
                .overflow_y_scroll()
                .track_scroll(reader)
                .on_scroll(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(info)
                .child(paragraph(title(a), 34. * s, BOLD, WHITE))
                .when(!desc.is_empty(), |v| {
                    v.child(paragraph(desc, 25. * s, REG, WHITE))
                })
                .children(rarity);
            return rect(0., 0., f.width, 540. * s)
                .child(label(
                    0.,
                    14. * s,
                    f.width,
                    g.title.clone(),
                    21. * s,
                    MED,
                    SILVER,
                ))
                .child(
                    rect((x - side) * 0.5 - 24. * s, 100. * s + dy, side, side).child(badge(
                        a,
                        side,
                        b.epic(),
                        sample,
                    )),
                )
                .child(body);
        }
        let text = paragraph(title(a), 32. * s, BOLD, WHITE)
            .line_clamp(2)
            .overflow_hidden()
            .text_align(TextAlign::Center);
        let body = paragraph(desc, 21. * s, REG, SILVER)
            .line_clamp(4)
            .overflow_hidden()
            .text_align(TextAlign::Center);
        rect(f.width - f.right, dy, f.right, 540. * s)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(16. * s))
            .child(badge(a, 162. * s, b.epic(), sample))
            .child(info.mt(px(9. * s)))
            .child(text)
            .when(!desc.is_empty(), |v| v.child(body))
            .children(rarity)
    }

    pub(super) fn couch_awards_view(&self, l: Layout, b: &AwardBrowser, cx: &mut Cx) -> Div {
        let f = Frame::new(l, self.couch_hints(), b.ticket);
        let s = f.s;
        let g = &self.games[b.game];
        let mut view = rect(0., 0., l.w, l.h).overflow_hidden().bg(rgb(NIGHT));
        let key = g.library_art(Soft);
        if key != "custom" {
            view = view
                .child(
                    picture(key, Soft, l.w, l.h, 0.)
                        .absolute()
                        .top_0()
                        .left_0()
                        .opacity(0.23),
                )
                .child(fade(l.w, l.h, 90., 0x101217ed, 0x10121720, 0.91))
                .child(fade(l.w, l.h, 0., 0x101217fa, 0x10121710, 0.64));
        }
        let mut header = rect(l.pad, 34. * s, f.width, 48. * s)
            .flex()
            .items_center()
            .justify_between()
            .child(
                row()
                    .gap(px(21. * s))
                    .child(
                        svg()
                            .path("dash-srez.svg")
                            .w(px(95. * s))
                            .h(px(23. * s))
                            .text_color(rgb(WHITE)),
                    )
                    .child(div().w(px(1.)).h(px(22. * s)).bg(rgba(0xffffff4a)))
                    .child(font("Достижения", 21. * s, MED, WHITE)),
            );
        if let Some((_, store, name, multiple)) = self.active_award_player(b.game) {
            let chip = row()
                .gap(px(12. * s))
                .child(icon(store.icon(), 22. * s, WHITE))
                .child(
                    font(name, 20. * s, MED, WHITE)
                        .max_w(px(f.width * 0.27))
                        .truncate(),
                );
            header = if multiple && b.reader.is_none() {
                header.child(
                    f.button(
                        Pad::Y,
                        chip.child(cap(Pad::Y, f.hints, s, false).ml(px(8. * s)))
                            .child(font("Сменить игрока", 17. * s, MED, SILVER)),
                        cx,
                    ),
                )
            } else {
                header.child(chip)
            };
        }
        let mut content = rect(l.pad, f.top, f.width, 540. * s);
        if b.reader.is_none() {
            content = content.child(self.award_list(&f, b, cx));
        }
        if let Some(n) = b.selected() {
            if !b.epic() {
                let awards = self.active_awards(b.game);
                let icons = b.visible().iter().copied().filter(|&idx| {
                    let a = &awards[idx];
                    !desktop::secret(a)
                        && a.image.is_none()
                        && a.remote.is_some()
                        && (b.reader.is_none() || n == idx)
                });
                self.load_award_rows(b.game, icons, cx);
            }
            content = content.child(self.award_focus(&f, b, n, cx));
        } else {
            let side = 118. * s;
            content = content.child(
                glyph(
                    f.width - (f.right + side) * 0.5,
                    270. * s,
                    "trophy",
                    side,
                    SILVER,
                )
                .opacity(0.27),
            );
        }
        view.child(header)
            .child(content.child(footer(&f, b, l.h - f.top - 88. * s, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn epic_badges_never_fall_back_to_local_steam_art() {
        let mut a = Award {
            name: "Путешественник".into(),
            description: String::new(),
            earned: true,
            image: Some("steam-fixture.jpg".into()),
            remote: Some("https://example.invalid/icon.jpg".into()),
            percent: None,
        };
        assert!(badge_image(&a, 64., true, Some(0)).is_none());
        a.remote = None;
        assert!(badge_image(&a, 64., true, None).is_none());
        assert!(badge_image(&a, 64., false, None).is_some());
        a.name = "Скрытое достижение".into();
        a.earned = false;
        assert!(badge_image(&a, 64., false, Some(0)).is_none());
    }

    #[::core::prelude::v1::test]
    fn secret_detail_never_exposes_unearned_text() {
        let mut a = Award {
            name: "Secret Achievement".into(),
            description: "Данные до открытия".into(),
            earned: false,
            image: Some("private.jpg".into()),
            remote: Some("private".into()),
            percent: None,
        };
        assert_eq!(title(&a), "Скрытое достижение");
        assert_eq!(description(&a), "Условия появятся после открытия");
        a.earned = true;
        assert_eq!(description(&a), a.description);
    }

    #[::core::prelude::v1::test]
    fn achievement_list_and_reader_clear_header_and_footer() {
        for (w, h) in [
            (960., 540.),
            (960., 720.),
            (1280., 720.),
            (1920., 1080.),
            (3440., 1440.),
        ] {
            let f = Frame::new(Layout::new(w, h, Tab::Library), Hints::Keyboard, 1);
            assert!(f.top > 82. * f.s);
            assert!(f.left > 548. * f.s);
            assert!(f.right > 500. * f.s);
            assert!(f.top + (170. + 4. * 76. + 68.) * f.s < h - 88. * f.s);
        }
    }
}
