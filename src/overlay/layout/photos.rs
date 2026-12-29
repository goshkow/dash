use super::*;
use crate::captures::{self, gallery::State, Batch, Capture, PAGE_SIZE};
use album::{Album, Command, Shot};

const GAP: f32 = 8.;

fn image_cell(demo: bool, photo: &Capture, pos: usize, w: f32, h: f32, full: bool) -> Div {
    let placeholder = move |error: bool| {
        column()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(icon(if error { "info" } else { "grid" }, 18.).text_color(rgb(DIM)))
            .when(full, |d| {
                d.child(small(if error {
                    "Снимок недоступен"
                } else {
                    "Загружаем снимок…"
                }))
            })
            .into_any_element()
    };
    let image = if demo {
        let kind = [Kind::News(1), Kind::News(0), Kind::Hero, Kind::News(2)][pos % 4];
        picture("cyberpunk", kind, w, h, 8.).object_fit(if full {
            ObjectFit::Contain
        } else {
            ObjectFit::Cover
        })
    } else if full {
        captures::preview(photo, w, h, 8.)
    } else {
        captures::thumbnail(photo, w, h, 8.)
    };
    div()
        .w(px(w))
        .h(px(h))
        .rounded(px(8.))
        .overflow_hidden()
        .bg(rgb(if full { 0x101011 } else { SURFACE }))
        .child(
            image
                .id((if full { "album-full" } else { "album-mini" }, pos))
                .with_loading(move || placeholder(false))
                .with_fallback(move || placeholder(true)),
        )
}

fn thumb(
    album: &Album,
    batch: &Batch,
    n: usize,
    demo: bool,
    width: f32,
    cx: &Context<Panel>,
) -> Stateful<Div> {
    let photo = &batch.rows[n];
    let pos = album.gallery.page * PAGE_SIZE + n;
    let active = album.cursor == n;
    let width = width.max(6.);
    let h = ((width - 4.) * 0.5625).round();
    let cell = column()
        .w(px(width))
        .flex_none()
        .gap(px(3.))
        .child(
            div()
                .relative()
                .rounded(px(10.))
                .overflow_hidden()
                .border_2()
                .border_color(rgb(if active { ACCENT } else { BG }))
                .child(image_cell(demo, photo, pos, width - 4., h, false))
                .when(album.gallery.selected.is_none(), |d| {
                    d.child(
                        row_center(20.)
                            .absolute()
                            .right(px(4.))
                            .bottom(px(4.))
                            .rounded(px(7.))
                            .bg(rgba(0x0a0c12cd))
                            .child(icon(if photo.is_local() { "camera" } else { "steam" }, 13.)),
                    )
                }),
        )
        .when(album.gallery.selected.is_none(), |d| {
            d.child(
                title(photo.date.clone(), 12., if active { WHITE } else { DIM })
                    .font_weight(FontWeight::NORMAL)
                    .text_align(TextAlign::Center),
            )
        });
    button(
        ("album-tile", pos),
        cell,
        album.action(Command::Focus(n)),
        cx,
    )
}

fn pager(album: &Album, batch: &Batch, cx: &Context<Panel>) -> Div {
    let gallery = &album.gallery;
    let selected = gallery.selected.and_then(|n| batch.rows.get(n));
    let arrow = |forward: bool| {
        let (enabled, action) = if selected.is_some() {
            (gallery.neighbor(forward).is_some(), Command::Step(forward))
        } else {
            (
                if forward {
                    batch.more
                } else {
                    gallery.page > 0
                },
                Command::Page(forward),
            )
        };
        let tile = row_center(34.).child(icon(if forward { "right" } else { "left" }, 16.));
        if enabled {
            button(
                if forward { "album-next" } else { "album-prev" },
                tile,
                album.action(action),
                cx,
            )
            .into_any_element()
        } else {
            tile.opacity(0.35).into_any_element()
        }
    };
    let label = if let Some(photo) = selected {
        let size = format!("{:.1}", photo.bytes as f64 / 1_048_576.).replace('.', ",");
        format!(
            "{}   ·   {}   ·   {size} МБ",
            if photo.is_local() { "DASH" } else { "Steam" },
            photo.date
        )
    } else {
        format!(
            "Страница {} из {}",
            gallery.page + 1,
            batch.total.div_ceil(PAGE_SIZE)
        )
    };
    row()
        .w_full()
        .h(px(50.))
        .flex_none()
        .gap(px(6.))
        .child(arrow(false))
        .child(
            column()
                .flex_1()
                .text_align(TextAlign::Center)
                .child(title(label, 13., WHITE))
                .when(selected.is_none(), |d| {
                    d.child(small("Стрелки для выбора · Enter для просмотра"))
                }),
        )
        .child(arrow(true))
}

fn shutter(album: &Album, width: f32, cx: &Context<Panel>) -> Div {
    let base = row()
        .flex_none()
        .h(px(33.))
        .gap(px(7.))
        .px(px(11.))
        .rounded(px(9.))
        .bg(rgb(0x25394d));
    let (secondary, color) = match album.shot {
        Shot::Idle => ("Только окно игры", DIM),
        Shot::Capturing => ("Окно игры", DIM),
        Shot::Failed(_) => ("Повторить", DIM),
        Shot::Saved => ("Снимок сохранён", 0x91e2be),
    };
    let bar = row()
        .w_full()
        .flex_none()
        .pb(px(10.))
        .gap(px(8.))
        .map(|r| {
            if album.shot == Shot::Capturing {
                r.child(
                    base.child(icon("camera", 16.).text_color(rgb(ACCENT)))
                        .child(title("Снимаем…", 14., ACCENT)),
                )
            } else {
                r.child(button(
                    "album-shutter",
                    base.child(icon("camera", 16.).text_color(rgb(ACCENT)))
                        .child(title("Сделать снимок", 14., WHITE))
                        .when(width >= 320., |d| {
                            d.child(small("F12").text_color(rgb(ACCENT)))
                        }),
                    album.action(Command::Take),
                    cx,
                ))
            }
        })
        .when(
            width >= 320. && !matches!(album.shot, Shot::Failed(_)),
            |d| {
                d.child(
                    small(secondary)
                        .text_color(rgb(color))
                        .flex_1()
                        .text_align(TextAlign::Right),
                )
            },
        )
        .when(width < 320. && album.shot == Shot::Saved, |d| {
            d.child(icon("check", 16.).text_color(rgb(color)))
        });
    column().w_full().flex_none().child(bar).when_some(
        if let Shot::Failed(reason) = album.shot {
            Some(reason)
        } else {
            None
        },
        |d, reason| {
            d.child(
                div()
                    .w_full()
                    .text_size(px(13.))
                    .line_height(px(17.))
                    .text_color(rgb(0xffc48b))
                    .pb(px(8.))
                    .child(reason),
            )
        },
    )
}

fn empty(text: &'static str, detail: &'static str) -> Div {
    column()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(9.))
        .child(
            row_center(48.)
                .rounded(px(15.))
                .child(icon("grid", 22.).text_color(rgb(DIM))),
        )
        .child(title(text, 16., WHITE))
        .child(
            div()
                .max_w(px(298.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(rgb(DIM))
                .text_align(TextAlign::Center)
                .child(detail),
        )
}

impl Panel {
    pub(in crate::overlay) fn photos(
        &self,
        app: &Launcher,
        game: &Game,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let album = &self.album;
        let gallery = &album.gallery;
        let width = self.window_inner_width(workspace::Win::Photos, w);
        let height = self.window_inner_height(workspace::Win::Photos, w);
        let ready = match &gallery.state {
            State::Ready(b) => Some(b),
            _ => None,
        };
        let selected = gallery
            .selected
            .filter(|&n| ready.is_some_and(|b| n < b.rows.len()));
        let label = match (ready, selected) {
            (Some(b), Some(n)) => {
                format!("Снимок {} из {}", gallery.page * PAGE_SIZE + n + 1, b.total)
            }
            (Some(b), _) if b.total > 0 => format!("Снимки · {}", b.total),
            _ => "Снимки".to_owned(),
        };
        let header = row()
            .w_full()
            .flex_none()
            .h(px(58.))
            .gap(px(12.))
            .child(button(
                "album-back",
                row()
                    .gap(px(4.))
                    .h(px(34.))
                    .px(px(8.))
                    .bg(rgb(SURFACE))
                    .child(icon("left", 14.))
                    .child(small("Esc")),
                album.action(Command::Back),
                cx,
            ))
            .child(
                column()
                    .flex_1()
                    .gap(px(2.))
                    .child(title(label, 16., WHITE))
                    .child(small(game.title.clone())),
            )
            .when(
                gallery.selected.is_none()
                    && album.shot != Shot::Capturing
                    && !matches!(gallery.state, State::Loading(_)),
                |d| {
                    d.child(button(
                        "album-reload",
                        row()
                            .h(px(34.))
                            .gap(px(6.))
                            .px(px(9.))
                            .bg(rgb(SURFACE))
                            .child(icon("history", 15.))
                            .when(width > 344., |b| b.child(title("Обновить", 13., WHITE))),
                        album.action(Command::Reload),
                        cx,
                    ))
                },
            );
        let area = column().flex_1().w_full().pb(px(7.)).child(header).when(
            gallery.selected.is_none() && !matches!(gallery.state, State::Loading(_) | State::Idle),
            |area| area.child(shutter(album, width, cx)),
        );
        let batch = match &gallery.state {
            State::Loading(_) => return area.child(blank("grid", "Загружаем снимки…")),
            State::Idle => {
                return area.child(empty(
                    "Снимки недоступны",
                    "Проверьте аккаунт и обновите список.",
                ))
            }
            State::Error(reason) => return area.child(empty("Не удалось открыть снимки", reason)),
            State::Ready(b) if b.rows.is_empty() => {
                return area.child(empty(
                    "Пока нет снимков",
                    "Нажмите «Сделать снимок». DASH сохранит кадр игры на этом компьютере.",
                ))
            }
            State::Ready(b) => b,
        };
        let area = if let Some(n) = selected {
            let strip = height >= 492. && width >= 300.;
            let h = (height - 170. - if strip { 62. } else { 0. }).max(40.);
            let pos = gallery.page * PAGE_SIZE + n;
            area.child(
                column()
                    .flex_1()
                    .justify_center()
                    .overflow_hidden()
                    .child(image_cell(app.demo, &batch.rows[n], pos, width, h, true)),
            )
            .when(strip, |d| {
                let start = n.saturating_sub(2).min(batch.rows.len().saturating_sub(5));
                let cw = ((width - 4. * GAP) / 5.).floor();
                d.child(
                    row()
                        .gap(px(GAP))
                        .h(px(60.))
                        .flex_none()
                        .justify_center()
                        .children(
                            (start..(start + 5).min(batch.rows.len()))
                                .map(|idx| thumb(album, batch, idx, app.demo, cw, cx)),
                        ),
                )
            })
        } else {
            let cols = album::columns(width);
            let cw = ((width - GAP * (cols - 1) as f32) / cols as f32).floor();
            let view = cx.entity();
            let version = album.version;
            let grid = uniform_list(
                "album-grid",
                batch.rows.len().div_ceil(cols),
                move |range, w, cx| {
                    view.update(cx, |panel, cx| {
                        let app = panel.owner.read(cx);
                        let album = &panel.album;
                        if album.version != version || !panel.can_view_album(w, app) {
                            return Vec::new();
                        }
                        let State::Ready(batch) = &album.gallery.state else {
                            return Vec::new();
                        };
                        range
                            .map(|index| {
                                let start = index * cols;
                                row().gap(px(GAP)).w_full().pb(px(8.)).children(
                                    (start..(start + cols).min(batch.rows.len()))
                                        .map(|n| thumb(album, batch, n, app.demo, cw, cx)),
                                )
                            })
                            .collect()
                    })
                },
            )
            .track_scroll(&album.scroll)
            .min_h_0()
            .flex_1()
            .w_full();
            area.child(grid)
        };
        area.child(pager(album, batch, cx))
    }
}
