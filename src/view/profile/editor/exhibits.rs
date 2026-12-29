use super::super::*;
use crate::{
    profile::{
        editor::exhibits::{Action, Key, Phase, State},
        showcases::{Item, Kind, Showcase},
    },
    view::product_page::{lines, paragraph},
};

const BLUE: u32 = 0x67c1f5;
mod collection;
mod favorite;
mod media;
mod text;

fn control(tile: Div, id: String, action: Action, s: &State, cx: &mut Cx) -> Button {
    let stamp = s.token;
    tile.id(format!("exhibit-{id}"))
        .cursor_pointer()
        .hover(|el| el.bg(rgb(0x285379)))
        .active(|el| el.opacity(0.8))
        .on_click(cx.listener(move |me, _, _, cx| {
            cx.stop_propagation();
            me.exhibit_action(stamp, action, cx);
        }))
}

fn button(
    x: f32,
    y: f32,
    w: f32,
    text: &'static str,
    action: Action,
    s: &State,
    cx: &mut Cx,
) -> Button {
    let primary = matches!(action, Action::Review | Action::Submit);
    let tile = rect(x, y, w, 36.)
        .rounded(px(4.))
        .bg(if primary {
            rgba(0x1977beff)
        } else {
            rgba(0xffffff16)
        })
        .flex()
        .justify_center()
        .items_center()
        .child(font(text, 14., MED, WHITE));
    control(tile, text.into(), action, s, cx)
}

// Order here follows Valve's EProfileCustomizationType enum. The editor
// always shows the actual option labels supplied for this account.
fn kind(id: u32) -> Option<Kind> {
    use Kind::*;
    Some(match id {
        1 => RareAchievements,
        2 => GameCollector,
        3 => Items,
        4 => Trades,
        5 => Badges,
        6 => FavoriteGame,
        7 => Screenshots,
        8 => Text,
        9 => Group,
        10 => Review,
        11 => WorkshopCollection,
        12 => Workshop,
        13 => Artwork,
        14 => Video,
        15 => Guide,
        16 => Guides,
        17 => Achievements,
        20 => Salien,
        21 => Award,
        22 => FeaturedArtwork,
        23 => Completionist,
        24 => Replay,
        _ => return None,
    })
}

fn thumbnail(item: &Item, w: f32, h: f32) -> Option<Div> {
    #[cfg(feature = "previews")]
    if item.image.is_empty() {
        let art = match item.app {
            1091500 => "cyberpunk",
            367520 => "hollow-knight",
            1174180 => "rdr2",
            1145360 => "hades",
            _ => return None,
        };
        return Some(rect(0., 0., w, h).child(picture(art, Small, w, h, 3.)));
    }
    if item.image.is_empty() {
        return None;
    }
    let key = (item.image.clone(), false);
    let photo = img(move |win: &mut Window, cx: &mut App| wardrobe::cached(&key, win, cx));
    Some(rect(0., 0., w, h).child(art::framed(photo, w, h, 3.).object_fit(ObjectFit::Cover)))
}

fn preview(row: &Showcase, w: f32, allowed: &dyn Fn(u32, &str) -> bool) -> Div {
    let mut tile = rect(0., 0., w, 48.).overflow_hidden();
    let mut x = 0.;
    let wide =
        row.kind.is_game() || matches!(row.kind, Kind::Artwork | Kind::Screenshots | Kind::Video);
    let size = if wide { 84. } else { 48. };
    let mut first = None;
    let mut filtered = false;
    for item in &row.items {
        if !allowed(item.app, &item.title) {
            filtered = true;
            continue;
        }
        if first.is_none() && !item.title.is_empty() {
            first = Some(item.title.as_str());
        }
        if x + size <= w {
            if let Some(image) = thumbnail(item, size, 48.) {
                tile = tile.child(image.left(px(x)));
                x += size + 6.;
            }
        }
    }
    let text = if !filtered && !row.description.is_empty() {
        row.description.as_str()
    } else {
        first.unwrap_or(&row.title)
    };
    if x + 76. <= w {
        x += if x > 0. { 6. } else { 0. };
        let stats = if filtered {
            String::new()
        } else {
            row.stats
                .iter()
                .map(|(n, title)| format!("{n} {title}"))
                .collect::<Vec<_>>()
                .join("   ·   ")
        };
        if stats.is_empty() {
            tile = tile.child(
                paragraph(text, w - x, 14., 20., 2, SOFT)
                    .left(px(x))
                    .top(px(4.)),
            );
        } else {
            tile = tile
                .child(label(x, 12., w - x, text.to_owned(), 15., MED, WHITE))
                .child(label(x, 35., w - x, stats, 13., REG, SOFT));
        }
    }
    tile
}

fn name(k: Key, title: &str) -> String {
    if k.0 == 0 {
        return "Без витрины".into();
    }
    if k.1 == 0 {
        return title.to_owned();
    }
    format!("{title} · №{}", k.1)
}

fn picker(mut d: Div, y: &mut f32, w: f32, i: usize, s: &State, cx: &mut Cx) -> Div {
    let active = s.draft.order[i];
    if s.draft.text(active).is_some() {
        d = d.child(button(
            0.,
            *y,
            w,
            "Изменить заголовок и текст",
            Action::Write(active),
            s,
            cx,
        ));
        *y += 42.;
    }
    let cols = if w >= 530. { 2 } else { 1 };
    let width = (w + 5.) / cols as f32 - 5.;
    let mut count = 0;
    for (k, title) in s.draft.choices(i) {
        let selected = k == s.draft.order[i];
        let option = rect(
            (count % cols) as f32 * (width + 5.),
            *y + (count / cols) as f32 * 37.,
            width,
            33.,
        )
        .rounded(px(3.))
        .bg(if selected {
            rgb(0x264967)
        } else {
            rgb(0x1b2b3a)
        })
        .child(label(
            11.,
            16.,
            width - 36.,
            name(k, title),
            14.,
            REG,
            WHITE,
        ))
        .when(selected, |row| {
            row.child(glyph(width - 23., 16., "check", 14., BLUE))
        });
        d = d.child(control(
            option,
            format!("pick-{i}-{count}"),
            Action::Select(i, k),
            s,
            cx,
        ));
        count += 1;
    }
    *y += ((count + cols - 1) / cols) as f32 * 37. + 8.;
    d
}

impl Launcher {
    pub(super) fn exhibits_panel(
        &self,
        w: f32,
        viewport: std::ops::Range<f32>,
        cx: &mut Cx,
    ) -> (Div, f32) {
        let s = &self.rt.decorations.editor.exhibits;
        let mut d = rect(0., 0., w, 0.);
        let mut y = 0.;
        let account = self.rt.steam.id.unwrap_or_default();
        let public = self
            .rt
            .decorations
            .get(account)
            .map(|p| p.showcases.as_slice())
            .unwrap_or_default();
        let allowed = self.profile_game_filter();
        let helper = match s.phase {
            Phase::Offline => s.note.unwrap_or("Не удалось загрузить доступные витрины."),
            Phase::Loading => "Загружаем витрины Steam…",
            Phase::Review if s.demo => "Предпросмотр. Изменения не отправляются в Steam.",
            Phase::Review => s
                .note
                .unwrap_or("Проверьте изменения. Изменённые витрины выделены голубым."),
            Phase::Saving => "Сохраняем и проверяем витрины в Steam…",
            Phase::ReadOnly => "Steam вернул противоречивые данные об играх в витринах. Пока доступен только просмотр.",
            Phase::Reconcile => s.note.unwrap_or("Steam не подтвердил все изменения. Проверьте текущее состояние витрин."),
            Phase::Ready if s.demo => "Предпросмотр. Изменения не отправляются в Steam.",
            Phase::Ready if s.draft.order.is_empty() => "У этого профиля пока нет мест для витрин.",
            Phase::Ready => s.note.unwrap_or(
                "Нажмите на название, чтобы выбрать или убрать витрину. Стрелки меняют порядок.",
            ),
        };
        let n = lines(helper, w, 14., REG, cx).max(1);
        d = d.child(paragraph(helper, w, 14., 20., n, SOFT));
        y += n as f32 * 20. + 13.;
        if s.phase == Phase::Offline {
            d = d.child(button(0., y, 132., "Повторить", Action::Reload, s, cx));
            y += 52.;
            for row in public {
                d = d
                    .child(label(0., y + 10., w, row.title.clone(), 15., MED, WHITE))
                    .child(preview(row, w, &allowed).top(px(y + 28.)));
                y += 96.;
            }
        }
        if s.phase == Phase::Review && !s.demo {
            d = d.child(label(
                0.,
                y + 10.,
                w,
                format!("Профиль Steam · {account}"),
                14.,
                MED,
                BLUE,
            ));
            y += 32.;
        }
        if matches!(s.phase, Phase::Review | Phase::Reconcile) {
            if let Some((panel, h)) = collection::confirmations(s, w, &allowed, cx) {
                d = d.child(panel.top(px(y)));
                y += h + 10.;
            }
        }
        if matches!(s.phase, Phase::Reconcile | Phase::ReadOnly) {
            d = d.child(button(
                0.,
                y,
                190.,
                if s.phase == Phase::Reconcile {
                    "Сверить со Steam"
                } else {
                    "Загрузить из Steam"
                },
                Action::Reload,
                s,
                cx,
            ));
            y += 46.;
        }
        let editing = s.phase == Phase::Ready;
        for (i, &k) in s.draft.order.iter().enumerate() {
            let row = s.previews.get(&k).or_else(|| {
                let kind = kind(k.0)?;
                let n = if s.demo { 0 } else { s.original_position(k)? };
                public.iter().filter(|p| p.kind == kind).nth(n)
            });
            let title = s
                .draft
                .choices(i)
                .find(|(key, _)| *key == k)
                .map_or("Витрина", |(_, title)| title);
            let style = s.draft.style(k).filter(|(_, opts)| opts.len() > 1);
            let copy = s.draft.text(k);
            let app = s.draft.favorite(k);
            let collection = s
                .draft
                .collection(k)
                .map(|ids| collection::Grid::new(ids, w - 24.));
            let media = media::Grid::new(s, k, w - 24.);
            let text_open = copy.is_some()
                && (s.writing.as_ref().is_some_and(|t| t.key == k)
                    || (s.phase == Phase::Review && s.changed(i)));
            let content_h = if text_open {
                0.
            } else if let Some(grid) = &collection {
                grid.height() + 8.
            } else if let Some(grid) = &media {
                grid.height() + 8.
            } else if copy.is_some() || row.is_some() || app.is_some() {
                60.
            } else {
                0.
            };
            let h = 52. + content_h + if style.is_some() { 37. } else { 0. };
            let mut slot = rect(0., y, w, h).rounded(px(5.)).bg(rgba(0x101822e5));
            if s.changed(i) {
                slot = slot.child(rect(0., 5., 3., h - 10.).bg(rgb(BLUE)));
            }
            let field_w = w - if editing { 94. } else { 20. };
            let field = rect(10., 8., field_w, 36.)
                .rounded(px(3.))
                .bg(rgba(0xffffff0e))
                .child(label(10., 18., 26., (i + 1).to_string(), 14., MED, BLUE))
                .child(label(
                    36.,
                    18.,
                    field_w - 66.,
                    name(k, title),
                    15.,
                    MED,
                    if k.0 == 0 { MUTED } else { WHITE },
                ));
            if editing {
                let arrow = if s.picker == Some(i) { "up" } else { "down" };
                slot = slot.child(control(
                    field.child(glyph(field_w - 24., 18., arrow, 14., SOFT)),
                    format!("open-{i}"),
                    Action::Open(i),
                    s,
                    cx,
                ));
                for (target, icon, x) in
                    [(i.wrapping_sub(1), "up", w - 78.), (i + 1, "down", w - 42.)]
                {
                    let active = s.draft.can_swap(i, target);
                    let tile = rect(x, 9., 32., 34.).rounded(px(3.)).child(glyph(
                        8.,
                        17.,
                        icon,
                        16.,
                        if active { SOFT } else { 0x425160 },
                    ));
                    slot = if active {
                        slot.child(control(
                            tile.bg(rgba(0xffffff0d)),
                            format!("{icon}-{i}"),
                            Action::Swap(i, target),
                            s,
                            cx,
                        ))
                    } else {
                        slot.child(tile)
                    };
                }
            } else {
                slot = slot.child(field);
            }
            if let Some(grid) = collection {
                slot = slot.child(grid.render(k, s, row, &allowed, cx));
            } else if let Some(grid) = media {
                let top = y + 52.;
                slot = slot.child(grid.render(
                    k,
                    s,
                    &allowed,
                    viewport.start - top..viewport.end - top,
                    cx,
                ));
            } else if let Some(app) = app {
                let area = favorite::selection(s, k, row, app, w - 24., &allowed);
                slot = if editing {
                    slot.child(control(
                        area,
                        format!("favorite-{i}"),
                        Action::Games(k, 0),
                        s,
                        cx,
                    ))
                } else {
                    slot.child(area)
                };
            } else if text_open {
                // Both the editable text and its preview follow this header.
            } else if let Some([title, notes]) = copy.filter(|_| row.is_none() || s.changed(i)) {
                let first = super::markup::parse(notes)
                    .into_iter()
                    .find(|line| !line.text.is_empty())
                    .map(|line| line.text)
                    .unwrap_or_default();
                let area = rect(12., 52., w - 24., 48.)
                    .rounded(px(3.))
                    .child(label(
                        0.,
                        11.,
                        w - 112.,
                        if title.is_empty() {
                            "Без заголовка"
                        } else {
                            title
                        }
                        .to_owned(),
                        15.,
                        MED,
                        WHITE,
                    ))
                    .child(label(0., 35., w - 26., first, 14., REG, SOFT));
                if editing {
                    let text = "Изменить";
                    slot = slot.child(control(
                        area.child(
                            label(w - 104., 11., 78., text, 13., MED, BLUE)
                                .text_align(TextAlign::Right),
                        ),
                        format!("text-{i}"),
                        Action::Write(k),
                        s,
                        cx,
                    ));
                } else {
                    slot = slot.child(area);
                }
            } else if let Some(content) = row {
                let area = preview(content, w - 24., &allowed)
                    .left(px(12.))
                    .top(px(52.));
                slot = if editing && copy.is_some() {
                    slot.child(control(area, format!("text-{i}"), Action::Write(k), s, cx))
                } else {
                    slot.child(area)
                };
            }
            if let Some((id, options)) = style {
                if let Some((_, label_text)) = options.iter().find(|(v, _)| v == id) {
                    let style = rect(10., h - 38., w - 20., 30.)
                        .rounded(px(3.))
                        .bg(rgba(0x67c1f517))
                        .child(label(
                            10.,
                            15.,
                            w - 66.,
                            format!("Стиль · {label_text}"),
                            13.,
                            MED,
                            BLUE,
                        ));
                    slot = if editing {
                        slot.child(control(
                            style.child(glyph(w - 43., 15., "right", 14., BLUE)),
                            format!("style-{i}"),
                            Action::Style(k),
                            s,
                            cx,
                        ))
                    } else {
                        slot.child(style)
                    };
                }
            }
            d = d.child(slot);
            y += h + 8.;
            if let Some(page) = s.games.as_ref().filter(|p| p.key == k) {
                let (content, height) = favorite::section(s, page, w, cx);
                d = d.child(content.top(px(y)));
                y += height + 12.;
            }
            if let Some(page) = s.media.as_ref().filter(|p| p.key == k && editing) {
                let (content, height) = media::section(
                    s,
                    page,
                    w,
                    &allowed,
                    viewport.start - y..viewport.end - y,
                    cx,
                );
                d = d.child(content.top(px(y)));
                y += height + 12.;
            }
            if let Some(copy) = copy.filter(|_| text_open) {
                let (section, height) = text::section(s, i, copy, w, cx);
                d = d.child(section.top(px(y)));
                y += height + 12.;
            }
            if s.picker == Some(i) {
                d = picker(d, &mut y, w, i, s, cx);
            }
        }
        y += 6.;
        if s.phase == Phase::Review {
            d = d.child(button(0., y, 92., "Назад", Action::Back, s, cx));
            if !s.demo {
                d = d.child(button(
                    w - 178.,
                    y,
                    178.,
                    "Сохранить в Steam",
                    Action::Submit,
                    s,
                    cx,
                ));
            }
            y += 48.;
        } else if editing {
            if s.dirty() {
                if !s.demo {
                    d = d.child(button(0., y, 160., "Проверить", Action::Review, s, cx));
                }
                d = d.child(button(
                    if s.demo { 0. } else { 168. },
                    y,
                    110.,
                    "Сбросить",
                    Action::Reset,
                    s,
                    cx,
                ));
            } else if !s.demo {
                d = d.child(button(0., y, 126., "Обновить", Action::Reload, s, cx));
            }
            y += 48.;
        }
        (d.h(px(y)), y)
    }
}
