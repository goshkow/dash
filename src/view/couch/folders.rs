use super::*;
use crate::couch::folders::Folder;

fn folder_window(width: f32, gap: f32, s: f32, cursor: usize) -> (usize, usize, f32) {
    let slots = ((width + gap) / (271. * s + gap)).floor().clamp(2., 8.) as usize;
    let first = (cursor + 1).saturating_sub(slots);
    let tile = (width + gap) / slots as f32 - gap;
    (first, slots, tile)
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn folder_pages_fit_televisions_and_keep_the_cursor_visible() {
    for (w, h) in [
        (900., 540.),
        (1280., 720.),
        (1920., 1080.),
        (2560., 1080.),
        (3840., 2160.),
    ] {
        let mut l = Layout::new(w, h, Tab::Library);
        l.top = Layout::FOLDERS_TOP * l.scale;
        for i in 0..=50 {
            let t = i as f32 / 50.;
            let pitch = l.grid_pitch(t);
            assert!(pitch >= l.card[1] + l.gap - 0.01);
            assert!(l.grid_top(t) + pitch + l.card[1] <= h - 84. * l.scale + 0.1);
        }
        let width = w - l.pad * 2.;
        for cursor in 0..40 {
            let (first, slots, tile) = folder_window(width, l.gap, l.scale, cursor);
            assert!((first..first + slots).contains(&cursor));
            assert!(((tile + l.gap) * slots as f32 - l.gap - width).abs() < 0.1);
            assert!(tile > 245. * l.scale);
            assert!(347. * l.scale + l.card[1] + 84. * l.scale < h);
        }
    }
}

impl Launcher {
    fn folder_tile(&self, folder: &Folder, selected: bool, w: f32, s: f32) -> Div {
        let h = 104. * s;
        let r = 15. * s;
        let mark = match folder.special {
            1 => "heart_on",
            3 => "disk",
            _ => "folder",
        };
        let mut tile = rect(0., 0., w, h);
        if selected {
            tile = tile.child(glow(w, h, r, s));
        }
        let mut face = rect(0., 0., w, h)
            .rounded(px(r))
            .overflow_hidden()
            .bg(linear_gradient(
                118.,
                linear_color_stop(rgb(if selected { 0x43536b } else { 0x2d3440 }), 0.),
                linear_color_stop(rgb(0x1d212a), 1.),
            ));
        // The small stack uses the same portrait artwork as the game grid.
        let cover = 51. * s;
        for (n, &i) in folder.covers.iter().enumerate().rev() {
            let Some(game) = self.games.get(i).filter(|g| self.visible(g)) else {
                continue;
            };
            let inset = n as f32 * 4. * s;
            let x = w - cover - (14. + 12. * (folder.covers.len() - n - 1) as f32) * s;
            let cw = cover - inset;
            let ch = cw * 1.5;
            let art = if local_art_fallback(game, Cover) {
                let side = cw * 0.72;
                rect(0., 0., cw, ch)
                    .rounded(px(5. * s))
                    .bg(rgb(NIGHT))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(local_game_icon(game, side, side * 0.18))
            } else if game.library_art(Cover) == "custom" {
                rect(0., 0., cw, ch)
                    .rounded(px(5. * s))
                    .bg(rgb(game.color))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(game_glyph(personal_icon(game), 21. * s, WHITE))
            } else {
                library_poster(game, cw, ch, 5. * s)
            };
            face = face.child(
                rect(x, (h - ch) * 0.5, cw, ch)
                    .rounded(px(5. * s))
                    .shadow_md()
                    .child(art)
                    .opacity(1. - n as f32 * 0.21),
            );
        }
        let room = w - 117. * s;
        tile.child(
            face.child(label(
                18. * s,
                38. * s,
                room,
                folder.name.clone(),
                20. * s,
                MED,
                WHITE,
            ))
            .child(glyph(18. * s, 70. * s, mark, 18. * s, ICE))
            .child(label(
                43. * s,
                70. * s,
                room - 24. * s,
                count(folder.count),
                16. * s,
                REG,
                SILVER,
            ))
            .child(cover_outline(w, h, r)),
        )
    }

    fn folder_strip(&self, l: Layout, cx: &mut Cx) -> Div {
        let folders = &self.rt.couch.folders;
        let s = l.scale;
        let width = l.w - l.pad * 2.;
        let (first, slots, tile_w) = folder_window(width, l.gap, s, folders.cursor.unwrap_or(0));
        let mut strip = rect(l.pad, 97. * s, width, 164. * s).child(label(
            0.,
            21. * s,
            width * 0.55,
            "Папки",
            24. * s,
            MED,
            WHITE,
        ));
        if folders.tiles.len() > slots {
            let arrows = [
                ("left", first.checked_sub(1), width - 84. * s),
                ("right", Some(first + slots), width - 38. * s),
            ];
            for (arrow, dest, x) in arrows {
                let button = rect(x, 2. * s, 38. * s, 38. * s)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(rgba(0xffffff1c))
                    .child(icon(arrow, 17. * s, WHITE));
                strip = if let Some(folder) = dest.and_then(|n| folders.tiles.get(n)) {
                    strip.child(control(
                        format!("tv-folders-{arrow}"),
                        button,
                        Press::Folder(folder.clone(), false),
                        cx,
                    ))
                } else {
                    strip.child(button.opacity(0.35))
                };
            }
        }
        for (n, folder) in folders.tiles.iter().enumerate().skip(first).take(slots) {
            let x = (n - first) as f32 * (tile_w + l.gap);
            let tile = self.folder_tile(folder, folders.cursor == Some(n), tile_w, s);
            strip = strip.child(control(
                format!("tv-folder-{n}"),
                tile.left(px(x)).top(px(55. * s)),
                Press::Folder(folder.clone(), true),
                cx,
            ));
        }
        strip
    }

    pub(super) fn couch_library_body(&self, mut l: Layout, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let folders = &state.folders;
        let strip = !folders.tiles.is_empty() && folders.opened.is_none() && !state.filtered();
        let s = l.scale;
        let width = l.w - 2. * l.pad;
        let mut body = rect(0., 0., l.w, l.h);
        l.top = if strip { Layout::FOLDERS_TOP } else { 192. } * s;
        if state.header_collapse < 1. {
            let y = l.top - 48. * s;
            let mut labels = rect(0., -l.top * state.header_collapse, l.w, l.top);
            if strip {
                labels = labels.child(self.folder_strip(l, cx));
            }
            let title = if state.filtered() {
                format!("«{}»", state.query())
            } else if let Some(f) = &folders.opened {
                f.name.clone()
            } else {
                state.tab.filters()[state.filter()].to_owned()
            };
            let back = folders.opened.is_some() || state.filtered();
            let heading = rect(l.pad, y - 22. * s, width - 330. * s, 44. * s)
                .flex()
                .items_center()
                .gap(px(14. * s))
                .when(back, |d| d.child(icon("left", 20. * s, SILVER)))
                .child(
                    font(title, 27. * s, MED, WHITE)
                        .max_w(px(width - 570. * s))
                        .truncate(),
                )
                .child(font(state.rows.len().to_string(), 19. * s, MED, SILVER));
            labels = if back {
                labels.child(control(
                    "tv-folder-back",
                    heading,
                    Press::Button(Pad::B),
                    cx,
                ))
            } else {
                labels.child(heading)
            };
            let sort = rect(l.w - l.pad - 298. * s, y - 22. * s, 298. * s, 44. * s)
                .flex()
                .items_center()
                .justify_end()
                .gap(px(10. * s))
                .child(icon("sort", 20. * s, SILVER))
                .child(font(folders.sort.label(), 18. * s, MED, WHITE))
                .child(icon("down", 15. * s, SILVER));
            labels = labels.child(control("tv-library-sort", sort, Press::SortLibrary, cx));
            body = body.child(labels.opacity(1. - state.header_collapse));
        }
        if state.rows.is_empty() {
            if (folders.opened.is_some() || strip) && !state.filtered() && state.filter() == 0 {
                let text = if self.rt.loading {
                    "Загружаем библиотеку…"
                } else if strip {
                    "Здесь появятся ваши игры"
                } else {
                    "В папке пока нет игр"
                };
                return body.child(
                    label(
                        l.pad,
                        (l.top + l.h - 75. * s) * 0.5,
                        width,
                        text,
                        24. * s,
                        MED,
                        SILVER,
                    )
                    .text_align(TextAlign::Center),
                );
            }
            return body.child(self.couch_empty(l, cx));
        }
        body.child(self.couch_cards(l, cx))
    }

    pub(super) fn couch_library_footer(&self, l: Layout, cx: &mut Cx) -> Div {
        let state = &self.rt.couch;
        let s = l.scale.min(l.w / 1290.);
        let hints = self.couch_hints();
        let width = l.w - l.pad * 2.;
        let mut left = row().gap(px(22. * s));
        if let Some(folder) = state
            .folders
            .cursor
            .and_then(|n| state.folders.tiles.get(n))
        {
            left = left
                .child(control(
                    "tv-folder-open",
                    hint_node(Pad::A, "Открыть", hints, s, false),
                    Press::Folder(folder.clone(), true),
                    cx,
                ))
                .child(hint(Pad::X, "Сортировка", hints, s, false, cx));
        } else if let Some(entry) = state.focused() {
            left = left.child(self.command_hint(
                entry,
                Pad::A,
                self.couch_primary(entry),
                s,
                false,
                cx,
            ));
            if let Some(extra) = self.couch_extra(entry) {
                left = left.child(self.command_hint(entry, Pad::X, extra, s, false, cx));
            }
        }
        let filter = if state.filter() != 0 {
            state.tab.filters()[state.filter()]
        } else if state.on_folder()
            || state
                .focused()
                .and_then(|e| self.couch_transfer(e))
                .is_some()
        {
            "Фильтры"
        } else {
            "Фильтры и порядок"
        };
        left = left
            .child(hint(Pad::Y, filter, hints, s, false, cx))
            .child(hint(Pad::Back, "Поиск", hints, s, false, cx));
        let mut footer = rect(l.pad, l.h - 63. * s, width, 44. * s)
            .flex()
            .items_center()
            .justify_between()
            .child(left);
        if let Some(entry @ Entry::Game(i, _)) = state.focused() {
            let game = &self.games[*i];
            if let Some(t) = self.couch_transfer(entry) {
                footer = footer.child(self.couch_meter(t, transfer::Slot::Footer, width, s));
            } else {
                let mut note = game.title.clone();
                if let Some(time) = play_time(game.time) {
                    note.push_str(&format!("   ·   {time}"));
                }
                footer = footer.child(
                    font(note, 17. * s, MED, SILVER)
                        .max_w(px((width - 900. * s).max(0.)))
                        .truncate(),
                );
            }
        }
        let back = if state.filtered() {
            "Сбросить поиск"
        } else {
            "Назад"
        };
        footer.child(
            row()
                .gap(px(30. * s))
                .child(hint(Pad::Start, "Меню", hints, s, false, cx))
                .child(hint(Pad::B, back, hints, s, false, cx)),
        )
    }
}
