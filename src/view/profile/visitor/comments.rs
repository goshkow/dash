use super::*;
use crate::profile::comments::{Action, Phase, Thread};
use dash_cm::profile_comments::{valid_text, MAX_BYTES, PAGE_SIZE};

fn control(t: &Thread, a: Action) -> A {
    A::Ui(Cmd::Comment(t.token, a))
}

fn command(
    t: &Thread,
    a: Action,
    title: &'static str,
    x: f32,
    y: f32,
    width: f32,
    cx: &mut Cx,
) -> Button {
    let strong = matches!(a, Action::Publish | Action::Review);
    click(
        format!("profile-comment-{title}"),
        rect(x, y, width, 31.)
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(if strong { 0x336a8cff } else { 0xffffff16 }))
            .child(font(title, 14., MED, WHITE)),
        control(t, a),
        cx,
    )
    .hover(move |d| d.bg(rgba(if strong { 0x407fa7ff } else { 0xffffff28 })))
}

// Keep the first and last pages reachable, replacing only real gaps with dots.
// The number of controls never depends on how large the Steam thread is.
fn page_links(current: u32, last: u32, slots: u32) -> Vec<Option<u32>> {
    let slots = slots.min(9);
    if last <= slots {
        return (1..=last).map(Some).collect();
    }
    if slots < 5 {
        return vec![Some(current)];
    }
    let slots = slots - (slots + 1) % 2;
    let mut links = Vec::with_capacity(slots as usize);
    if current <= slots - 3 {
        links.extend((1..=slots - 2).map(Some));
        links.extend([None, Some(last)]);
    } else if last - current < slots - 3 {
        links.extend([Some(1), None]);
        links.extend((last - slots + 3..=last).map(Some));
    } else {
        let radius = (slots - 5) / 2;
        links.extend([Some(1), None]);
        links.extend((current - radius..=current + radius).map(Some));
        links.extend([None, Some(last)]);
    }
    links
}

fn pager(t: &Thread, (current, last): (u32, u32), w: f32, top: bool, cx: &mut Cx) -> Div {
    let mut bar = rect(0., 0., w, 32.);
    let mut right = w - 12.;
    if top && t.phase == Phase::Ready && t.can_post() {
        right -= 114.;
        bar = bar.child(command(
            t,
            Action::Write,
            "Написать",
            right + 8.,
            0.,
            106.,
            cx,
        ));
    } else if w >= 420. {
        let status = if t.phase == Phase::Fetch {
            "Загрузка…".to_owned()
        } else if let Some(p) = &t.page {
            format!(
                "{}–{} из {}",
                p.start + 1,
                (p.start + PAGE_SIZE).min(p.total),
                p.total
            )
        } else {
            String::new()
        };
        right -= 114.;
        bar =
            bar.child(label(right, 16., 114., status, 13., REG, INK).text_align(TextAlign::Right));
    }
    let stride = (9. * (last.ilog10() + 1) as f32 + 16.).max(34.);
    let links = page_links(current, last, ((right - 12. - 68.) / stride) as u32);
    let scope = if top { "head" } else { "foot" };
    let mut x = 46.;
    for link in links {
        let active = link == Some(current);
        let tile = rect(x, 0., stride - 4., 32.)
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .child(font(
                link.map_or_else(|| "…".into(), |n| n.to_string()),
                14.,
                MED,
                if active {
                    WHITE
                } else if link.is_some() {
                    0x9bd5ff
                } else {
                    MUTED
                },
            ));
        bar = if active {
            bar.child(tile.bg(rgba(0x336a8cff)))
        } else if let Some(n) = link.filter(|_| t.phase == Phase::Ready) {
            bar.child(
                click(
                    format!("comments-{scope}-{n}"),
                    tile,
                    control(t, Action::Jump(n)),
                    cx,
                )
                .hover(|s| s.bg(rgba(0xffffff21))),
            )
        } else {
            bar.child(tile)
        };
        x += stride;
    }
    for (left, name, action, forward) in [
        (12., "left", Action::Previous, false),
        (x, "right", Action::Next, true),
    ] {
        let tile = rect(left, 0., 30., 32.)
            .rounded(px(5.))
            .bg(rgba(0xffffff16))
            .child(glyph(7., 16., name, 16., WHITE));
        bar = if t.phase == Phase::Ready && t.step(forward).is_some() {
            bar.child(
                click(
                    format!("comments-{scope}-{name}"),
                    tile,
                    control(t, action),
                    cx,
                )
                .hover(|s| s.bg(rgba(0xffffff35))),
            )
        } else {
            bar.child(tile.opacity(0.35))
        };
    }
    bar
}

fn composer(t: &Thread, owner: &str, w: f32, cx: &mut Cx) -> (Div, f32) {
    let mut bar = rect(0., 0., w, 0.);
    let token = t.token;
    let tw = w - 24.;
    let mut y = 10.;
    if t.composing() {
        let txt = t.draft.text.trim();
        let review = t.phase != Phase::Writing;
        let name = if owner.is_empty() {
            "Публикация в Steam".to_owned()
        } else {
            format!("Профиль Steam   ·   {owner}")
        };
        bar = bar.child(label(12., y + 9., tw, name, 13., MED, INK));
        y += 26.;
        if review {
            let count = lines(txt, tw - 24., 15., REG, cx);
            let height = 20. * count as f32 + 20.;
            bar = bar.child(
                rect(12., y, tw, height)
                    .rounded(px(5.))
                    .bg(rgba(0xffffff0e))
                    .child(
                        paragraph(txt, tw - 24., 15., 20., count, WHITE)
                            .top(px(10.))
                            .left(px(12.)),
                    ),
            );
            y += height + 8.;
        } else {
            bar = bar.child(
                rect(12., y, tw, 42.)
                    .id("comment-input")
                    .rounded(px(5.))
                    .border_1()
                    .border_color(rgba(0x99cced88))
                    .bg(rgba(0x00000066))
                    .cursor_text()
                    .child(rect(10., 6., tw - 20., 30.).child(t.draft.field(
                        "Напишите комментарий…",
                        true,
                        15.,
                    )))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |app, e: &MouseDownEvent, _, cx| {
                            app.comment_cursor(token, e);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            );
            y += 50.;
        }
        if t.phase == Phase::Posting {
            bar = bar.child(label(12., y + 15., tw, "Публикуем в Steam…", 14., REG, INK));
        } else {
            let valid = valid_text(txt);
            let left = if review {
                "Видно в Steam".to_string()
            } else if let Some(message) = t.notice {
                message.into()
            } else if !txt.is_empty() && !valid && txt.len() <= MAX_BYTES {
                "Проверьте текст".to_string()
            } else {
                format!("{} / {} Б", txt.len(), MAX_BYTES)
            };
            bar = bar.child(label(
                12.,
                y + 15.,
                (tw - 256.).max(40.),
                left,
                13.,
                REG,
                if (valid || txt.is_empty()) && t.notice.is_none() {
                    INK
                } else {
                    0xffb392
                },
            ));
            if review {
                bar = bar
                    .child(command(t, Action::Edit, "Изменить", w - 255., y, 100., cx))
                    .child(command(
                        t,
                        Action::Publish,
                        "Опубликовать",
                        w - 147.,
                        y,
                        135.,
                        cx,
                    ));
            } else {
                if valid {
                    bar = bar.child(command(
                        t,
                        Action::Review,
                        "Просмотреть",
                        w - 142.,
                        y,
                        130.,
                        cx,
                    ));
                }
                bar = bar.child(command(
                    t,
                    Action::Cancel,
                    "Отмена",
                    w - if valid { 236. } else { 98. },
                    y,
                    86.,
                    cx,
                ));
            }
        }
        y += 41.;
    } else if let Some(pages) = t.pages().filter(|&(_, last)| last > 1) {
        bar = bar.child(pager(t, pages, w, true, cx).top(px(y)));
        y += 42.;
        if let Some(note) = t.notice {
            let count = lines(note, tw, 14., REG, cx);
            bar = bar.child(
                paragraph(note, tw, 14., 19., count, INK)
                    .top(px(y))
                    .left(px(12.)),
            );
            y += 19. * count as f32 + 6.;
        }
    } else {
        let refresh = t.phase == Phase::Fetch;
        let mut available = tw;
        if t.can_post() && !refresh {
            bar = bar.child(command(t, Action::Write, "Написать", w - 118., y, 106., cx));
            available -= 114.;
        }
        let status = if refresh {
            "Загружаем комментарии…".into()
        } else if let Some(note) = t.notice {
            note.to_string()
        } else if let Some(p) = &t.page {
            if p.total > 0 {
                format!(
                    "{}–{} из {}",
                    p.start + 1,
                    (p.start + PAGE_SIZE).min(p.total),
                    p.total
                )
            } else {
                "Комментариев пока нет".into()
            }
        } else {
            String::new()
        };
        let count = lines(&status, available, 14., REG, cx);
        bar = bar.child(
            paragraph(&status, available, 14., 19., count, INK)
                .top(px(y + if count > 1 { 0. } else { 6. }))
                .left(px(12.)),
        );
        y += (count as f32 * 19.).max(31.) + 5.;
    }
    (bar.h(px(y)), y)
}

struct Row<'a> {
    author: &'a str,
    avatar: &'a str,
    text: &'a str,
    time: &'a str,
    id: u64,
    votes: u32,
}

impl Row<'_> {
    fn render(self, w: f32, thread: Option<(&Thread, u64)>, cx: &mut Cx) -> (Div, f32) {
        let tw = w - 68.;
        let full = lines(self.text, tw, 14., REG, cx);
        let collapsible = thread.is_some() && full > 6;
        let expanded = thread.is_some_and(|(t, _)| t.expanded == Some(self.id));
        let n = if collapsible && !expanded { 5 } else { full };
        let base = 37. + 19. * n as f32;
        let h = base + if collapsible { 32. } else { 0. };
        let avatar = if self.avatar.is_empty() {
            let first = self.author.chars().next().unwrap_or('•').to_string();
            rect(0., 0., 34., 34.)
                .rounded(px(5.))
                .bg(rgba(0x729abb3a))
                .flex()
                .items_center()
                .justify_center()
                .child(font(first, 17., MED, 0xb9dbef))
        } else {
            artwork(self.avatar, 34., 34., false)
        };
        let mut meta = row()
            .absolute()
            .left(px(56.))
            .top(px(7.))
            .w(px(tw))
            .gap(px(8.))
            .child(
                font(self.author.to_owned(), 14., MED, 0x9bd5ff)
                    .min_w(px(0.))
                    .truncate(),
            )
            .child(font(self.time.to_owned(), 12., REG, MUTED).flex_none());
        if self.votes > 0 {
            meta = meta.child(
                row()
                    .gap(px(4.))
                    .flex_none()
                    .child(icon("thumb-up", 13., INK))
                    .child(font(self.votes.to_string(), 12., REG, INK)),
            );
        }
        let identity = rect(0., 0., w, 26.)
            .child(rect(11., 8., 34., 34.).child(avatar))
            .child(meta);
        let mut item = rect(0., 0., w, h)
            .border_t_1()
            .border_color(rgba(0xffffff0c))
            .child(
                paragraph(self.text, tw, 14., 19., n, INK)
                    .left(px(56.))
                    .top(px(27.)),
            );
        item = if let Some((t, author)) = thread.filter(|(t, author)| {
            t.phase == Phase::Ready && *author != t.subject() && dash_cm::is_person(*author)
        }) {
            item.child(
                click(
                    format!("profile-author-{}", self.id),
                    identity,
                    control(t, Action::Author(author)),
                    cx,
                )
                .hover(|style| style.opacity(0.78)),
            )
        } else {
            item.child(identity)
        };
        if let Some((t, _)) = thread.filter(|_| collapsible) {
            item = item.child(
                click(
                    format!("profile-comment-expand-{}", self.id),
                    label(
                        56.,
                        base + 11.,
                        145.,
                        if expanded {
                            "Свернуть"
                        } else {
                            "Читать дальше"
                        },
                        14.,
                        MED,
                        0x9bd5ff,
                    ),
                    control(t, Action::Expand(self.id)),
                    cx,
                )
                .hover(|s| s.underline()),
            );
        }
        (item, h)
    }
}

impl Launcher {
    pub(super) fn comment_panel(&self, data: &Details, w: f32, cx: &mut Cx) -> Option<(Div, f32)> {
        let p = &data.public;
        let thread = self.profile_comments();
        let live = thread.and_then(|t| t.page.as_ref());
        if thread.is_none() && p.comments.is_empty() && p.total_comments.is_none() {
            return None;
        }
        let title = live.map(|p| p.total).or(p.total_comments).map_or_else(
            || "Комментарии".to_owned(),
            |n| format!("Комментарии   {n}"),
        );
        let mut panel = rect(0., 0., w, 0.)
            .rounded(px(6.))
            .overflow_hidden()
            .bg(rgba(CARD))
            .child(heading(w, &title, data.accent));
        let mut y = 40.;
        if let Some(t) = thread {
            if t.phase == Phase::Ready {
                panel = panel.child(icon_button(
                    "comments-reload",
                    w - 37.,
                    4.,
                    "refresh",
                    control(t, Action::Refresh),
                    cx,
                ));
            }
            // The profile HTML may arrive before the signed-in thread. Keep
            // its rows in place instead of adding a transient loading banner.
            if live.is_none()
                && !p.comments.is_empty()
                && t.notice.is_none()
                && !t.pages().is_some_and(|(_, last)| last > 1)
            {
                y += 6.;
            } else {
                let (tools, height) = composer(t, &data.name, w, cx);
                panel = panel.child(tools.top(px(y)));
                y += height;
            }
        } else {
            y += 6.;
        }
        let rows_top = y;
        if let Some((t, page)) = thread.zip(live) {
            for c in &page.comments {
                let fallback = format!("Игрок {}", c.author as u32);
                let author = if !c.name.is_empty() {
                    &c.name
                } else if c.author == t.subject() && !data.name.is_empty() {
                    &data.name
                } else {
                    self.rt
                        .steam
                        .people
                        .get(&c.author)
                        .map(|p| &p.name)
                        .unwrap_or(&fallback)
                };
                let time = if c.timestamp == 0 {
                    String::new()
                } else {
                    crate::library::age(c.timestamp.into())
                };
                let (item, h) = Row {
                    author,
                    avatar: &c.avatar,
                    text: &c.text,
                    time: &time,
                    id: c.id,
                    votes: c.upvotes,
                }
                .render(w, Some((t, c.author)), cx);
                panel = panel.child(item.top(px(y)));
                y += h;
            }
        } else {
            for c in &p.comments {
                let (item, h) = Row {
                    author: &c.name,
                    avatar: &c.image,
                    text: &c.text,
                    time: &c.time,
                    id: 0,
                    votes: 0,
                }
                .render(w, None, cx);
                panel = panel.child(item.top(px(y)));
                y += h;
            }
        }
        if let Some(t) = thread.filter(|t| !t.composing()) {
            if let Some(pages) = t.pages().filter(|&(_, last)| last > 1) {
                if y - rows_top >= 300. {
                    panel = panel.child(pager(t, pages, w, false, cx).top(px(y + 4.)));
                    y += 40.;
                }
                // The profile ends here. A short last page must not clamp the
                // scroll offset and move the upper pager out from under the pointer.
                let min_height = rows_top + PAGE_SIZE as f32 * 56. + 40.;
                return Some((panel.h(px(y + 6.)), y.max(min_height) + 6.));
            }
        }
        Some((panel.h(px(y + 6.)), y + 6.))
    }
}

#[cfg(test)]
mod tests {
    use super::page_links;

    #[test]
    fn comment_pager_keeps_current_and_endpoints_in_the_available_width() {
        assert_eq!(page_links(1, 3, 5), [Some(1), Some(2), Some(3)]);
        assert_eq!(
            page_links(9, 20, 7),
            [Some(1), None, Some(8), Some(9), Some(10), None, Some(20)]
        );
        assert_eq!(page_links(9, 20, 3), [Some(9)]);
        for last in 2..40 {
            for current in 1..=last {
                for slots in 5..=12 {
                    let links = page_links(current, last, slots);
                    assert!(links.len() <= slots.min(9) as usize);
                    assert_eq!(links.first(), Some(&Some(1)));
                    assert_eq!(links.last(), Some(&Some(last)));
                    assert!(links.contains(&Some(current)));
                    let numbers: Vec<_> = links.iter().flatten().collect();
                    assert!(numbers.windows(2).all(|pair| pair[0] < pair[1]));
                }
            }
        }
    }
}
