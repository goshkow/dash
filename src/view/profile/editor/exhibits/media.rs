//! The numbered frames belong to the editable form, never the public showcase order.
use super::*;
use crate::profile::{editor::exhibits::media::Picker, gallery, showcases};
use std::ops::Range;

const GAP: f32 = 8.;
const CAPTION: f32 = 28.;
const TOP: f32 = 82.;

struct Tiles {
    cols: usize,
    width: f32,
    image: f32,
}

impl Tiles {
    fn new(width: f32, cols: usize) -> Self {
        let width = (width + GAP) / cols as f32 - GAP;
        let image = (width * 0.56)
            .round()
            .clamp(64., if cols == 1 { 144. } else { 104. });
        Self { cols, width, image }
    }

    fn height(&self, n: usize) -> f32 {
        (self.image + CAPTION + GAP) * n.div_ceil(self.cols) as f32 - GAP
    }

    fn tile(&self, i: usize, view: &Range<f32>) -> Option<Div> {
        let x = (self.width + GAP) * (i % self.cols) as f32;
        let h = self.image + CAPTION;
        let y = (h + GAP) * (i / self.cols) as f32;
        (y + h >= view.start && y <= view.end).then(|| {
            rect(x, y, self.width, h)
                .rounded(px(7.))
                .overflow_hidden()
                .bg(rgba(0xffffff0e))
        })
    }

    fn label(&self, d: Div, caption: String, active: bool, marked: bool) -> Div {
        let mut d = d.child(
            label(
                7.,
                self.image + 14.,
                self.width - 14.,
                caption,
                13.,
                MED,
                if active { BLUE } else { WHITE },
            )
            .text_center(),
        );
        if active || marked {
            d = d.child(
                rect(0., 0., self.width, self.image + CAPTION)
                    .rounded(px(7.))
                    .border_2()
                    .border_color(rgb(BLUE)),
            );
        }
        if marked {
            d = d.child(
                rect(self.width - 27., 6., 21., 21.)
                    .rounded_full()
                    .bg(rgb(0x125079))
                    .child(glyph(3., 10.5, "check", 15., WHITE)),
            );
        }
        d
    }

    fn photo(&self, item: Option<&gallery::Item>, fallback: &'static str) -> Div {
        let (w, h) = (self.width, self.image);
        let frame = rect(0., 0., w, h).bg(rgba(0x0000003a)).overflow_hidden();
        let icon = move || glyph((w - 21.) / 2., h / 2., fallback, 21., BLUE);
        let Some(item) = item else {
            return frame.child(icon());
        };
        #[cfg(feature = "previews")]
        if item.thumbnail.is_empty() && (101..=110).contains(&item.id) {
            // sample_page repeats four games, with one more local still per round.
            let game = match item.app {
                Some(1091500) => "cyberpunk",
                Some(2073850) => "finals",
                Some(1174180) => "rdr2",
                Some(1145360) => "hades",
                _ => return frame.child(icon()),
            };
            let shot = ((item.id - 101) / 4) as u8;
            return frame.child(
                picture(game, art::Kind::News(shot), w, h, 5.)
                    .object_fit(ObjectFit::Contain)
                    .with_fallback(move || icon().into_any_element()),
            );
        }
        // Use the static album thumbnail only. Never fetch the full-size publication here.
        if !item
            .thumbnail
            .starts_with("https://images.steamusercontent.com/ugc/")
            || showcases::media_source(&item.thumbnail).is_none()
        {
            return frame.child(icon());
        }
        let key = (item.thumbnail.clone(), false);
        let photo = img(move |win: &mut Window, cx: &mut App| wardrobe::cached(&key, win, cx));
        frame.child(
            art::framed(photo, w, h, 5.)
                .object_fit(ObjectFit::Contain)
                .with_fallback(move || icon().into_any_element()),
        )
    }
}

fn visible(item: &gallery::Item, allowed: &dyn Fn(u32, &str) -> bool) -> bool {
    item.id != 0 && allowed(item.app.unwrap_or_default(), &item.game)
}

fn symbol(key: Key) -> &'static str {
    if key.0 == 7 {
        "camera"
    } else {
        "grid"
    }
}

fn title(item: &gallery::Item) -> String {
    [&item.title, &item.game, &item.date]
        .into_iter()
        .find(|s| !s.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| format!("№{}", item.id))
}

pub(super) struct Grid<'a> {
    slots: &'a [u64],
    width: f32,
    tiles: Tiles,
    review: Vec<usize>,
}

impl<'a> Grid<'a> {
    pub(super) fn new(s: &'a State, key: Key, width: f32) -> Option<Self> {
        let slots = s.draft.media(key)?;
        let cols = slots.len().min(if width >= 374. { 4 } else { 2 });
        let review = (0..slots.len())
            .filter(|&i| s.phase == Phase::Review && s.media_changed(key, i))
            .collect();
        Some(Self {
            slots,
            width,
            tiles: Tiles::new(width, cols),
            review,
        })
    }

    pub(super) fn height(&self) -> f32 {
        self.tiles.height(self.slots.len()) + 24. * self.review.len() as f32
    }

    pub(super) fn render(
        &self,
        key: Key,
        s: &State,
        allowed: &dyn Fn(u32, &str) -> bool,
        view: Range<f32>,
        cx: &mut Cx,
    ) -> Div {
        let mut d = rect(12., 52., self.width, self.height());
        let edit = s.phase == Phase::Ready;
        for (i, &id) in self.slots.iter().enumerate() {
            let Some(tile) = self.tiles.tile(i, &view) else {
                continue;
            };
            let active = s
                .media
                .as_ref()
                .is_some_and(|p| p.key == key && p.slot == i);
            let changed = s.media_changed(key, i);
            let item = s.media_selection(key, i).filter(|v| v.id == id && id != 0);
            let hidden = item.is_some_and(|v| !visible(v, allowed));
            let (symbol, caption) = if hidden {
                ("eye-off", "Скрыто".into())
            } else if active {
                (symbol(key), "Закрыть".into())
            } else if id == 0 {
                (
                    "plus",
                    if changed {
                        "Очищено"
                    } else if edit {
                        "Добавить"
                    } else {
                        "Пусто"
                    }
                    .into(),
                )
            } else if let Some(item) = item {
                (symbol(key), title(item))
            } else {
                (symbol(key), format!("№{id}"))
            };
            let tile = tile
                .child(self.tiles.photo(item.filter(|_| !hidden), symbol))
                .child(
                    rect(6., 6., 22., 21.)
                        .rounded(px(5.))
                        .bg(rgba(0x000000b5))
                        .child(
                            label(0., 10.5, 22., (i + 1).to_string(), 12., MED, WHITE)
                                .text_center(),
                        ),
                );
            let tile = self.tiles.label(tile, caption, active, changed);
            d = if edit {
                d.child(control(
                    tile,
                    format!("media-{}-{}-{i}", key.0, key.1),
                    Action::Media(key, i),
                    s,
                    cx,
                ))
            } else {
                d.child(tile)
            };
        }
        // A caption may be absent, duplicated or truncated. Show the exact
        // publication matched by Steam before the user submits the form.
        let mut y = self.tiles.height(self.slots.len()) + 14.;
        for &i in &self.review {
            let id = self.slots[i];
            let change = if id == 0 {
                "Будет очищено".into()
            } else if s
                .media_selection(key, i)
                .is_some_and(|v| !visible(v, allowed))
            {
                "Скрыто".into()
            } else {
                format!("Публикация №{id}")
            };
            d = d.child(label(
                2.,
                y,
                self.width - 4.,
                format!("Место {}  ·  {change}", i + 1),
                13.,
                MED,
                BLUE,
            ));
            y += 24.;
        }
        d
    }
}

pub(super) fn section(
    s: &State,
    page: &Picker,
    w: f32,
    allowed: &dyn Fn(u32, &str) -> bool,
    view: Range<f32>,
    cx: &mut Cx,
) -> (Div, f32) {
    let Some(slots) = s.draft.media(page.key) else {
        return (div(), 0.);
    };
    let Some(&current) = slots.get(page.slot) else {
        return (div(), 0.);
    };
    let close = Action::Media(page.key, page.slot);
    let album = if page.key.0 == 7 {
        "Мои снимки"
    } else {
        "Мои иллюстрации"
    };
    let mut panel = rect(0., 0., w, 0.)
        .rounded(px(8.))
        .bg(rgba(0x0d1824f2))
        .child(label(
            12.,
            24.,
            w - 178.,
            format!("{album}  ·  Место {}", page.slot + 1),
            15.,
            MED,
            WHITE,
        ))
        .child(control(
            rect(w - 43., 8., 32., 32.)
                .rounded(px(6.))
                .child(glyph(8., 16., "x", 16., SOFT)),
            "media-close".into(),
            close,
            s,
            cx,
        ));
    if page.can_clear() {
        panel = panel.child(button(
            w - 158.,
            6.,
            108.,
            "Очистить",
            Action::ClearMedia,
            s,
            cx,
        ));
    }
    let mut location = format!("Публичный альбом  ·  Стр. {}", page.page);
    if page.parts() > 1 {
        location.push_str(&format!("  ·  Часть {}/{}", page.number(), page.parts()));
    }
    panel = panel.child(label(12., 59., w - 112., location, 13., REG, SOFT));
    for (forward, symbol, x) in [(false, "left", w - 82.), (true, "right", w - 43.)] {
        if page.can_step(forward) && !page.loading {
            let tile = rect(x, 43., 32., 32.)
                .rounded(px(6.))
                .bg(rgba(0xffffff16))
                .child(glyph(8., 16., symbol, 16., WHITE));
            panel = panel.child(control(
                tile,
                format!("media-page-{symbol}"),
                Action::MediaPage(forward),
                s,
                cx,
            ));
        }
    }
    let width = w - 24.;
    let tiles = Tiles::new(width, if width >= 500. { 4 } else { 2 });
    let mut body = rect(12., TOP, width, 0.);
    let mut n = 0;
    if !page.loading && page.error.is_none() {
        let view = view.start - TOP..view.end - TOP;
        for item in page.visible().iter().filter(|v| visible(v, allowed)) {
            let i = n;
            n += 1;
            let Some(tile) = tiles.tile(i, &view) else {
                continue;
            };
            let chosen = current == item.id;
            let available = s.draft.media_available(page.key, page.slot, item.id);
            let label = if chosen {
                "Выбрано".into()
            } else if !available {
                "Уже занято".into()
            } else {
                title(item)
            };
            let tile = tiles.label(
                tile.child(tiles.photo(Some(item), symbol(page.key))),
                label,
                chosen,
                chosen,
            );
            body = if available || chosen {
                body.child(control(
                    tile,
                    format!("media-item-{}", item.id),
                    if chosen {
                        close
                    } else {
                        Action::ChooseMedia(item.id)
                    },
                    s,
                    cx,
                ))
            } else {
                body.child(tile.opacity(0.55))
            };
        }
    }
    let height = if n > 0 {
        tiles.height(n)
    } else {
        let caption = if page.loading {
            "Загружаем альбом…"
        } else {
            page.error.unwrap_or("Здесь нет доступных публикаций.")
        };
        let lines = lines(caption, width - 12., 14., REG, cx).max(1);
        body = body.child(
            paragraph(caption, width - 12., 14., 20., lines, SOFT)
                .top(px(12.))
                .left(px(6.))
                .text_center(),
        );
        let h = 24. + lines as f32 * 20.;
        if page.error.is_some() && !page.loading {
            body = body.child(button(
                (width - 130.) / 2.,
                h,
                130.,
                "Повторить",
                Action::RetryMedia,
                s,
                cx,
            ));
            h + 40.
        } else {
            h
        }
    };
    let h = TOP + height + 12.;
    (panel.h(px(h)).child(body.h(px(height))), h)
}
