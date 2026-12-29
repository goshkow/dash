use super::product_page::loading_tile;
use super::*;
use crate::captures::{
    self as files,
    gallery::{Action as Go, State},
    Batch, Capture, Export, PAGE_SIZE,
};
use gpui::{Animation, AnimationExt, StyledImage};
use std::time::Duration;

const GAP: f32 = 18.;

fn action(go: Go) -> A {
    A::Ui(Cmd::Captures(go))
}

fn grid(w: f32) -> (usize, f32, f32) {
    let columns = match ((w + GAP) / 270.).floor() as usize {
        0 | 1 => 1,
        2 => 2,
        3 => 3,
        4 | 5 => 4,
        _ => 6,
    };
    let width = (w + GAP) / columns as f32 - GAP;
    (columns, width, (width * 9. / 16.).round())
}

// Keep keyboard row scrolling and drawing tied to the same header breakpoint.
fn header(w: f32, pager: bool, reload: bool) -> (f32, bool, f32) {
    let controls = if pager { 232. } else { 0. } + if reload { 124. } else { 0. };
    let wrap = controls > 0. && w < controls + 430.;
    (controls, wrap, if wrap { 156. } else { 110. })
}

fn source(photo: &Capture, x: f32, y: f32) -> Div {
    let pill = rect(x, y, 74., 25.)
        .rounded(px(9.))
        .bg(rgba(0x0d1117df))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.));
    if photo.is_local() {
        let store = photo.source();
        pill.when(store != Store::Local, |s| {
            s.child(icon(store.icon(), 15., WHITE))
        })
        .child(
            svg()
                .path("dash-srez.svg")
                .w(px(if store == Store::Local { 52. } else { 42. }))
                .h(px(13.))
                .text_color(rgb(WHITE)),
        )
    } else {
        pill.child(icon("steam", 15., WHITE))
            .child(font("Steam", 13., MED, WHITE))
    }
}

fn size(n: u64) -> String {
    if n < 1000 {
        format!("{n} Б")
    } else {
        super::hub::bytes(n).replace('.', ",")
    }
}

fn notice(
    d: Div,
    w: f32,
    h: f32,
    title: &str,
    body: &str,
    button: Option<(&str, A)>,
    cx: &mut Cx,
) -> (Div, f32) {
    use super::product_page::{lines, paragraph};
    let y = (h * 0.44).max(171.);
    let width = w.min(540.);
    let rows = lines(body, width, 16., REG, cx).max(1);
    let mut d = d
        .child(
            rect(w / 2. - 32., y - 70., 64., 64.)
                .rounded_full()
                .bg(rgb(PANEL))
                .child(glyph(
                    18.,
                    32.,
                    if button.is_some() { "info" } else { "grid" },
                    28.,
                    SOFT,
                )),
        )
        .child(
            label(0., y + 28., w, title.to_owned(), 22., BOLD, WHITE).text_align(TextAlign::Center),
        )
        .child(
            paragraph(body, width, 16., 23., rows, SOFT)
                .left(px((w - width) / 2.))
                .top(px(y + 54.))
                .text_align(TextAlign::Center),
        );
    let bottom = y + 54. + rows as f32 * 23.;
    if let Some((title, target)) = button {
        d = d.child(btn(
            "captures-notice",
            w / 2. - 76.,
            bottom + 22.,
            152.,
            40.,
            title,
            "",
            target,
            cx,
        ));
    }
    (d, h.max(bottom + if button.is_some() { 96. } else { 42. }))
}

impl Launcher {
    pub(crate) fn capture_grid_geometry(&self) -> (usize, f32, f32) {
        let w = self.studio.page_width - 2. * self.studio.pad;
        let state = &self.rt.captures;
        let paged = state.page > 0 || matches!(&state.state, State::Ready(b) if b.more);
        let (cols, _, height) = grid(w);
        (cols, header(w, paged, true).2, height + 58.)
    }

    fn capture_hint(&self, i: usize) -> String {
        if !self.games[i].available(None, true) {
            return "После установки игры вы сможете делать снимки в оверлее DASH.".into();
        }
        if self.rt.prefs.disable_overlay {
            return "Чтобы делать снимки в игре, включите оверлей в настройках DASH.".into();
        }
        "Нажмите F12 в игре или выберите «Сделать снимок» в оверлее DASH.".into()
    }

    fn capture_image(&self, photo: &Capture, pos: usize, w: f32, h: f32, full: bool) -> Div {
        let radius = if h < 76. { 7. } else { 15. };
        let tile = rect(0., 0., w, h)
            .rounded(px(radius))
            .overflow_hidden()
            .bg(rgb(0x0e0f11));
        let motion = self.motion;
        let fallback = move |error: bool| {
            if !error {
                return loading_tile(w, h, radius, motion).into_any_element();
            }
            let mut placeholder =
                rect(0., 0., w, h)
                    .rounded(px(radius))
                    .bg(rgb(PANEL))
                    .child(glyph(
                        w / 2. - 12.,
                        h / 2. - if full { 18. } else { 0. },
                        "info",
                        24.,
                        MUTED,
                    ));
            if full {
                placeholder = placeholder.child(
                    label(0., h / 2. + 18., w, "Снимок недоступен", 16., REG, SOFT)
                        .text_align(TextAlign::Center),
                );
            }
            placeholder.into_any_element()
        };
        let image = || {
            #[cfg(any(test, feature = "previews"))]
            if self.demo {
                let (game, kind) = if self.rt.captures.owner.is_some_and(|s| !s.includes_steam()) {
                    ("aw2", Hero)
                } else {
                    ("cyberpunk", [News(1), News(0), Hero, News(2)][pos % 4])
                };
                return picture(game, kind, w, h, radius).object_fit(if full {
                    ObjectFit::Contain
                } else {
                    ObjectFit::Cover
                });
            }
            if full {
                files::preview(photo, w, h, radius)
            } else {
                files::thumbnail(photo, w, h, radius)
            }
        };
        tile.child(
            image()
                .id((
                    if full {
                        "capture-large"
                    } else {
                        "capture-thumb"
                    },
                    pos,
                ))
                .with_loading(move || fallback(false))
                .with_fallback(move || fallback(true)),
        )
    }

    fn capture_exports(&self, photo: &Capture, pos: usize, w: f32, cx: &mut Cx) -> Div {
        let gallery = &self.rt.captures;
        let steam = photo.steam_page().is_some();
        let compact = w < 780.;
        let mut bar = rect(0., 0., w, 80.);
        let mut x = 0.;
        let controls = [
            (Export::Save, "Сохранить PNG", "download", 160.),
            (Export::Copy, "Копировать", "", 120.),
            (
                Export::Reveal,
                if compact {
                    "В папке"
                } else {
                    "Показать в папке"
                },
                "folder",
                if compact { 104. } else { 177. },
            ),
            (
                Export::Steam,
                if photo.is_local() {
                    "Иллюстрации Steam"
                } else {
                    "Скриншоты Steam"
                },
                "external",
                198.,
            ),
        ];
        for (request, title, symbol, width) in controls {
            if request == Export::Steam && !steam {
                continue;
            }
            let left = if request == Export::Steam {
                w - width
            } else {
                x
            };
            bar = bar.child(
                btn(
                    format!("capture-share-{pos}-{}", request as u8),
                    left,
                    0.,
                    width,
                    38.,
                    title,
                    symbol,
                    action(Go::Share(request, pos)),
                    cx,
                )
                .opacity(if gallery.exporting() { 0.55 } else { 1. }),
            );
            x += width + 8.;
        }
        let hint = if gallery.exporting() {
            "Подготовка снимка…"
        } else if let Some(message) = gallery.export_status {
            message
        } else if steam && photo.is_local() {
            "В Steam выберите «Загрузить иллюстрацию» и прикрепите свой PNG."
        } else if steam {
            "Откройте Steam → «Вид» → «Записи и скриншоты» и выберите снимок."
        } else if photo.source() == Store::Epic {
            "Игра из Epic Games. Поделитесь файлом PNG или скопируйте снимок."
        } else {
            "Ctrl+S — сохранить копию в полном размере. Ctrl+C — скопировать изображение."
        };
        bar.child(label(0., 57., w, hint, 13., REG, SOFT))
    }

    fn capture_viewer(
        &self,
        mut d: Div,
        batch: &Batch,
        n: usize,
        w: f32,
        h: f32,
        top: f32,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let base = self.rt.captures.page * PAGE_SIZE;
        let strip = h - top >= 420. && batch.rows.len() > 1;
        let available = (h - top - if strip { 188. } else { 106. }).max(196.);
        let image = self
            .capture_image(&batch.rows[n], base + n, w, available, true)
            .top(px(top));
        d = if self.motion && !self.demo {
            d.child(image.with_animation(
                ("capture-in", base + n),
                Animation::new(Duration::from_millis(160)).with_easing(motion::smooth),
                move |photo, t| photo.opacity(0.82 + 0.18 * t).top(px(top + 4. * (1. - t))),
            ))
        } else {
            d.child(image)
        };
        d = d.child(
            self.capture_exports(&batch.rows[n], base + n, w, cx)
                .top(px(top + available + 14.)),
        );
        if strip {
            let count = ((w / 106.).floor() as usize)
                .clamp(1, 9)
                .min(batch.rows.len());
            let first = n.saturating_sub(count / 2).min(batch.rows.len() - count);
            let left = (w - count as f32 * 106. + 10.) / 2.;
            for index in first..first + count {
                let x = left + (index - first) as f32 * 106.;
                let thumbnail = self
                    .capture_image(&batch.rows[index], base + index, 96., 54., false)
                    .left(px(x))
                    .top(px(top + available + 102.));
                if index == n {
                    d = d.child(thumbnail).child(
                        rect(x - 4., top + available + 98., 104., 62.)
                            .rounded(px(11.))
                            .border_2()
                            .border_color(rgb(WHITE)),
                    );
                } else {
                    d = d.child(
                        click(
                            format!("capture-pick-{index}"),
                            thumbnail.opacity(0.66),
                            action(Go::Focus(base + index)),
                            cx,
                        )
                        .hover(|s| s.opacity(1.)),
                    );
                }
            }
        }
        (d, h.max(top + available + 106.))
    }

    pub(super) fn captures_page(&self, i: usize, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let valid = self.captures_valid(i);
        let mut d = rect(0., if valid { 0. } else { self.scroll }, w, h).child(
            click(
                "capture-back",
                rect(0., 37., 109., 38.)
                    .rounded_full()
                    .bg(rgba(0x111111bf))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(icon("back", 18., WHITE))
                    .child(font("Назад", 14., MED, WHITE)),
                A::Back,
                cx,
            )
            .hover(|s| s.bg(rgb(HOVER))),
        );
        if !valid {
            return notice(
                d,
                w,
                h,
                "Галерея закрыта",
                "Вернитесь к игре и откройте скриншоты в нужном профиле.",
                None,
                cx,
            );
        }
        let s = &self.rt.captures;
        let batch = match &s.state {
            State::Ready(b) => Some(b),
            _ => None,
        };
        let focus = batch.and_then(|b| s.selected.filter(|n| *n < b.rows.len()).map(|n| (b, n)));
        let base = s.page * PAGE_SIZE;
        let show_pager = focus.is_some() || s.page > 0 || batch.is_some_and(|b| b.more);
        let reload = focus.is_none() && batch.is_some();
        let (control_w, wrap, top) = header(w, show_pager, reload);
        let title_w = w - 136. - if wrap { 0. } else { control_w };
        let game = &self.games[i].title;
        let (heading, caption) = if let Some((b, n)) = focus {
            let item = &b.rows[n];
            (
                game.as_str(),
                format!("{}   ·   {}", item.date, size(item.bytes)),
            )
        } else {
            ("Скриншоты", game.clone())
        };
        d = d.child(label(
            126.,
            41.,
            title_w,
            heading.to_owned(),
            if w < 660. { 24. } else { 28. },
            BOLD,
            WHITE,
        ));
        if let Some((b, n)) = focus {
            d = d.child(source(&b.rows[n], 126., 62.)).child(label(
                210.,
                75.,
                title_w - 84.,
                caption,
                15.,
                REG,
                SOFT,
            ));
        } else {
            d = d.child(label(126., 75., title_w, caption, 15., REG, SOFT));
        }
        let y = if wrap { 100. } else { 36. };
        if reload {
            let compact = show_pager && w < control_w;
            let refresh_w = if compact { 40. } else { 114. };
            d = d.child(btn(
                "capture-reload",
                w - refresh_w,
                y,
                refresh_w,
                40.,
                if compact { "" } else { "Обновить" },
                if compact { "refresh" } else { "" },
                action(Go::Reload),
                cx,
            ));
        }
        if show_pager {
            let left = if wrap { 0. } else { w - control_w };
            if let Some(b) = batch {
                let range = if let Some((_, n)) = focus {
                    format!("{} из {}", base + n + 1, b.total)
                } else if b.rows.is_empty() {
                    String::new()
                } else {
                    format!("{}–{} из {}", base + 1, base + b.rows.len(), b.total)
                };
                d = d.child(
                    label(left, y + 20., 124., range, 15., MED, SOFT).text_align(if wrap {
                        TextAlign::Left
                    } else {
                        TextAlign::Right
                    }),
                );
            }
            for (forward, name, x) in [(false, "left", left + 136.), (true, "right", left + 184.)] {
                let go = if focus.is_some() {
                    s.neighbor(forward).map(|_| Go::Step(forward))
                } else if forward {
                    batch.filter(|b| b.more).map(|_| Go::Page(s.page + 1))
                } else {
                    s.page.checked_sub(1).map(Go::Page)
                };
                d = if let Some(go) = go {
                    d.child(round(
                        format!("capture-{name}"),
                        x,
                        y,
                        40.,
                        name,
                        action(go),
                        cx,
                    ))
                } else {
                    d.child(glyph(x + 10., y + 20., name, 20., MUTED).opacity(0.46))
                };
            }
        }
        if let Some((b, n)) = focus {
            return self.capture_viewer(d, b, n, w, h, top, cx);
        }
        let (cols, cw, ch) = grid(w);
        let row = ch + 58.;
        let batch = match &s.state {
            State::Idle | State::Loading(_) => {
                for n in 0..cols * 2 {
                    let x = (n % cols) as f32 * (cw + GAP);
                    let y = top + (n / cols) as f32 * row;
                    d = d
                        .child(
                            loading_tile(cw, ch, 15., self.motion)
                                .left(px(x))
                                .top(px(y)),
                        )
                        .child(
                            loading_tile(cw * 0.57, 14., 6., self.motion)
                                .left(px(x))
                                .top(px(y + ch + 14.)),
                        );
                }
                return (d, h.max(top + 2. * row));
            }
            State::Error(e) => {
                return notice(
                    d,
                    w,
                    h,
                    "Не удалось открыть галерею",
                    e,
                    Some(("Повторить", action(Go::Reload))),
                    cx,
                )
            }
            State::Ready(b) if b.rows.is_empty() => {
                return notice(
                    d,
                    w,
                    h,
                    "Пока нет скриншотов",
                    &self.capture_hint(i),
                    None,
                    cx,
                );
            }
            State::Ready(b) => b,
        };
        for (n, item) in batch.rows.iter().enumerate() {
            let x = (n % cols) as f32 * (cw + GAP);
            let y = top + (n / cols) as f32 * row;
            if y + row < self.scroll - 22. || y > self.scroll + h + 22. {
                continue;
            }
            let tile = rect(x, y, cw, ch + 36.)
                .child(self.capture_image(item, base + n, cw, ch, false))
                .child(source(item, 10., 10.))
                .child(label(
                    2.,
                    ch + 20.,
                    cw - 93.,
                    item.date.clone(),
                    15.,
                    MED,
                    WHITE,
                ))
                .child(
                    label(cw - 89., ch + 20., 87., size(item.bytes), 14., REG, MUTED)
                        .text_align(TextAlign::Right),
                )
                .child(
                    rect(0., 0., cw, ch)
                        .rounded(px(15.))
                        .border_1()
                        .border_color(rgba(0xffffff1c))
                        .hover(|s| s.border_color(rgba(0xffffff88))),
                );
            if s.cursor == Some(n) {
                d = d.child(
                    rect(x - 4., y - 4., cw + 8., ch + 8.)
                        .rounded(px(19.))
                        .border_2()
                        .border_color(rgb(WHITE)),
                );
            }
            d = d.child(click(
                format!("capture-{}", base + n),
                tile,
                action(Go::Focus(base + n)),
                cx,
            ));
        }
        (
            d,
            h.max(top + batch.rows.len().div_ceil(cols) as f32 * row + 12.),
        )
    }
}
