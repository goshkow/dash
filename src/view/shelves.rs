use super::*;

#[derive(Clone, Copy)]
struct DragGame {
    src: usize,
    id: usize,
}
struct DragPreview {
    key: &'static str,
    text: String,
}
impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut row = div()
            .flex()
            .gap(px(12.))
            .items_center()
            .p(px(9.))
            .w(px(235.))
            .bg(rgb(0x303030))
            .rounded(px(12.))
            .shadow_lg();
        if self.key != "" && self.key != "custom" {
            row = row.child(picture(self.key, Cover, 33., 49., 6.));
        }
        row.child(
            font(self.text.clone(), 14., MED, WHITE)
                .truncate()
                .max_w(px(167.)),
        )
    }
}

impl Launcher {
    pub(crate) fn drop_game(&mut self, src: usize, id: usize, dest: usize, before: Option<usize>) {
        if id >= self.games.len()
            || !self.visible(&self.games[id])
            || before == Some(id) && src == dest
        {
            return;
        }
        let shelves = &mut self.studio.shelves;
        if src >= shelves.len() || dest >= shelves.len() {
            return;
        }
        let kind = shelves[dest].special;
        if kind == 3 && !self.games[id].installed() {
            return;
        }
        if src != dest {
            if shelves[src].special == 0 {
                shelves[src].items.retain(|i| *i != id);
            }
            if kind == 1 {
                self.games[id].favorite = true;
            }
            if shelves[src].special == 1 && kind == 2 {
                self.games[id].favorite = false;
            }
        }
        let items = &mut shelves[dest].items;
        items.retain(|&i| i != id);
        let index = before
            .and_then(|to| items.iter().position(|&i| i == to))
            .unwrap_or(items.len());
        items.insert(index, id);
        shelves[dest].folded = false;
        self.sort = 0;
        self.save();
    }

    fn news_strip(&self, mut d: Div, w: f32, cx: &mut Cx) -> (Div, f32) {
        if self.rt.prefs.hide_library_news {
            return (d, 0.);
        }
        let mut items = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| self.public_game(g))
            .filter_map(|(i, g)| self.rt.feed.get(&g.uid).map(|s| (i, g, s)))
            .collect::<Vec<_>>();
        if items.is_empty() {
            return (d, 0.);
        }
        items.sort_by_key(|(_, _, s)| std::cmp::Reverse(s.timestamp));
        let cols = if w >= 1120. {
            4
        } else if w >= 790. {
            3
        } else {
            2
        };
        let count = items.len().min(cols);
        let start = if count == items.len() {
            0
        } else {
            self.studio.news_cursor % items.len()
        };
        let width = ((w + 16.) / count as f32 - 16.).min(480.);
        let height = (width * 0.49).min(191.);
        let total = height + 155.;
        let pad = self.studio.pad;
        d = d.child(
            rect(
                -pad,
                -self.studio.inset[1],
                w + pad * 2.,
                total + self.studio.inset[1],
            )
            .bg(rgb(0x1e1e1f))
            .child(fade(
                w + pad * 2.,
                total + self.studio.inset[1],
                180.,
                0x383531a8,
                0x1e1e1f00,
                1.,
            )),
        );
        if self.scroll > total + TOP_NAV {
            return (d, total);
        }
        d = d.child(label(0., 40., w - 140., "Что нового", 23., BOLD, WHITE));
        let len = items.len();
        if len > count {
            let prev = (start + len - count) % len;
            let next = (start + count) % len;
            d = d
                .child(round(
                    "news-prev",
                    w - 80.,
                    22.,
                    36.,
                    "left",
                    A::FeedPage(prev, -(count as isize)),
                    cx,
                ))
                .child(round(
                    "news-next",
                    w - 36.,
                    22.,
                    36.,
                    "right",
                    A::FeedPage(next, count as isize),
                    cx,
                ));
        }
        let cursor = start as f32 + self.studio.news_motion.offset;
        let mut strip = rect(0., 74., w, height + 58.).overflow_hidden();
        for n in cursor.floor() as isize..cursor.ceil() as isize + count as isize {
            let x = (n as f32 - cursor) * (width + 16.);
            let visible = ((x + width).min(w - x) / width).clamp(0., 1.);
            if visible <= 0. {
                continue;
            }
            let (i, g, s) = items[n.rem_euclid(len as isize) as usize];
            let art = if let Some(path) = &s.image {
                art::framed(img(path.clone()), width, height, 12.)
            } else {
                picture(g.key, Small, width, height, 12.)
            };
            let tile = rect(x, 0., width, height + 52.)
                .opacity(motion::smooth(visible))
                .child(art)
                .child(label(
                    0.,
                    height + 17.,
                    width,
                    s.title.clone(),
                    14.5,
                    MED,
                    WHITE,
                ))
                .child(rect(0., height + 33., 17., 17.).child(picture(
                    g.key,
                    art::Kind::AppIcon(g.steam),
                    17.,
                    17.,
                    4.,
                )))
                .child(label(
                    24.,
                    height + 41.,
                    width - 24.,
                    format!("{}  ·  {}", g.title, s.date),
                    13.,
                    REG,
                    MUTED,
                ));
            strip = strip.child(
                click(format!("news-item-{n}-{i}"), tile, A::FeedArticle(i), cx)
                    .hover(|s| s.opacity(0.82)),
            );
        }
        (d.child(strip), total)
    }
    pub(super) fn library_view(&self, mut d: Div, w: f32, h: f32, cx: &mut Cx) -> (Div, f32) {
        let (base, offset) = self.news_strip(d, w, cx);
        d = rect(0., offset, w, 188.);
        let ids = self.results();
        let allowed: std::collections::HashSet<_> = ids.iter().copied().collect();
        let filtered = self.studio.only_favorites || self.filter.is_some() || self.installed;
        let flat = self.studio.flat || !self.query.is_empty() || self.studio.only_favorites;
        let mut order = vec![usize::MAX; self.games.len()];
        if self.sort != 0 {
            for (pos, &i) in ids.iter().enumerate() {
                order[i] = pos;
            }
        }
        let compact = w < 850.;
        let tools = if compact { 302. } else { 346. };
        let sw = (w - tools - 217.).clamp(140., 330.);
        let add_x = if compact { w - 166. } else { w - 346. };
        d = d
            .child(label(
                0.,
                60.,
                w - tools - sw - 15.,
                "Библиотека",
                if compact { 27. } else { 30. },
                BOLD,
                WHITE,
            ))
            .child(self.search_field(w - tools - sw - 12., 42., sw, cx))
            .child(label(
                0.,
                92.,
                w - 305.,
                format!(
                    "{}   ·   {} установлено",
                    count(ids.len()),
                    ids.iter().filter(|&&i| self.games[i].installed()).count()
                ),
                14.,
                REG,
                MUTED,
            ))
            .child(btn(
                "add",
                add_x,
                42.,
                166.,
                40.,
                "Добавить игру",
                "plus",
                A::Show(D::Add),
                cx,
            ))
            .child(btn(
                "filters",
                if compact { w - 302. } else { w - 166. },
                42.,
                if compact { 124. } else { 166. },
                40.,
                if filtered {
                    "Выбрано"
                } else {
                    "Фильтры"
                },
                "filter",
                A::Show(D::Filters),
                cx,
            ))
            .child(btn(
                "create",
                0.,
                123.,
                if compact { 42. } else { 158. },
                37.,
                if compact { "" } else { "Новая папка" },
                "plus",
                A::Show(D::NewShelf),
                cx,
            ));
        let count = self.download_count();
        let downloads = if count > 0 {
            format!("Загрузки  ·  {count}")
        } else {
            "Загрузки".to_owned()
        };
        let left = if compact { 50. } else { 168. };
        let right = w - if compact { 402. } else { 466. }
            + motion::smooth(self.studio.flat_mix) * if compact { 122. } else { 145. };
        d = d
            .child(btn(
                "downloads",
                left,
                123.,
                (right - left - 10.).min(156.),
                37.,
                &downloads,
                "download",
                A::Go(P::Downloads),
                cx,
            ))
            .child(btn(
                "sort",
                right,
                123.,
                if compact { 154. } else { 179. },
                37.,
                ["Мой порядок", "По алфавиту", "По времени"][self.sort],
                "sort",
                A::Sort,
                cx,
            ));
        let grouping = w - if compact { 240. } else { 277. };
        if !flat {
            let close = self.studio.shelves.iter().any(|s| !s.folded);
            d = d.child(btn(
                "fold-all",
                grouping,
                123.,
                if compact { 112. } else { 135. },
                37.,
                if compact {
                    if close {
                        "Свернуть"
                    } else {
                        "Раскрыть"
                    }
                } else if close {
                    "Свернуть все"
                } else {
                    "Раскрыть все"
                },
                if close { "up" } else { "down" },
                A::Ui(Cmd::FoldAll(close)),
                cx,
            ));
        }
        let bw = if compact { 72. } else { 86. };
        d = d
            .child(
                click(
                    "groups",
                    rect(w - bw - 46., 123., bw, 37.)
                        .rounded(px(10.))
                        .bg(rgb(if !flat { 0x414141 } else { 0x2a2a2a }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(7.))
                        .when(!compact, |el| el.child(icon("folder", 16., SOFT)))
                        .child(font("Папки", 14., MED, if !flat { WHITE } else { MUTED })),
                    A::Ui(Cmd::ChangeView),
                    cx,
                )
                .hover(|el| el.bg(rgb(0x484848))),
            )
            .child(btn(
                "layout",
                w - 38.,
                123.,
                38.,
                37.,
                "",
                if self.list { "grid" } else { "list" },
                A::List,
                cx,
            ));
        d = base.child(d);
        let mut y = 209. + offset;
        if ids.is_empty() {
            let empty = !self.games.iter().any(|g| self.visible(g));
            let (title, action, cmd) = if empty && self.games.iter().any(|g| g.owned) {
                ("Все игры скрыты", "Скрытые игры", A::Show(D::Hidden))
            } else if empty {
                (
                    "Здесь появятся ваши игры",
                    "Подключения",
                    A::Show(D::Profile),
                )
            } else {
                (
                    "Подходящих игр нет",
                    "Сбросить фильтры",
                    A::Ui(Cmd::ResetFilters),
                )
            };
            return (
                d.child(
                    panel(0., y - 17., w, 172., 16.)
                        .child(label(26., 38., w - 50., title, 21., BOLD, WHITE))
                        .child(btn("empty", 26., 104., 202., 42., action, "arrow", cmd, cx)),
                ),
                y + 200.,
            );
        }
        let cols = if self.list {
            1
        } else {
            (w / 175.).floor().clamp(4., 10.) as usize
        };
        let gap = (w * 0.012).clamp(14., 21.).floor();
        let cw = (w + gap) / cols as f32 - gap;
        let step = if self.list {
            85.
        } else {
            (cw * 1.5).round() + 80.
        };
        for (n, shelf) in self.studio.shelves.iter().enumerate() {
            if flat && shelf.special != if self.studio.only_favorites { 1 } else { 2 } {
                continue;
            }
            let mut items: Vec<_> = if flat {
                ids.clone()
            } else {
                shelf
                    .items
                    .iter()
                    .copied()
                    .filter(|i| {
                        allowed.contains(i)
                            && match shelf.special {
                                1 => self.games[*i].favorite,
                                3 => self.games[*i].installed(),
                                _ => true,
                            }
                    })
                    .collect()
            };
            if !flat && self.sort != 0 {
                items.sort_by_key(|&i| order[i]);
            }
            if items.is_empty() && (shelf.special != 0 || filtered) && !flat {
                continue;
            }
            let name = if flat {
                if !self.query.is_empty() {
                    format!("Поиск «{}»", self.query)
                } else if self.studio.only_favorites {
                    "Избранное".into()
                } else {
                    "Все игры".into()
                }
            } else {
                shelf.name.clone()
            };
            let custom = !flat && shelf.special == 0;
            let open = if flat {
                1.
            } else if !self.motion {
                if shelf.folded {
                    0.
                } else {
                    1.
                }
            } else {
                motion::smooth(shelf.expansion)
            };
            let header = rect(0., y - 22., if custom { w - 134. } else { w }, 42.)
                .flex()
                .items_center()
                .gap(px(11.))
                .rounded(px(9.))
                .when(!flat, |d| {
                    d.child(
                        div()
                            .relative()
                            .w(px(17.))
                            .h(px(17.))
                            .child(icon("right", 17., SOFT).absolute().opacity(1. - open))
                            .child(icon("down", 17., SOFT).absolute().opacity(open)),
                    )
                    .when(custom, |el| el.child(icon("folder", 19., SOFT)))
                })
                .child(font(name, 20., BOLD, WHITE).max_w(px(w - 272.)).truncate())
                .child(font(items.len().to_string(), 15., MED, MUTED));
            if flat {
                d = d.child(header);
            } else {
                let mut header = click(format!("shelf{n}"), header, A::Ui(Cmd::Collapse(n)), cx)
                    .hover(|s| s.bg(rgba(0xffffff07)))
                    .drag_over::<DragGame>(|s, _, _, _| s.bg(rgb(0x403d36)))
                    .on_drop(cx.listener(move |app, drag: &DragGame, _, cx| {
                        app.drop_game(drag.src, drag.id, n, None);
                        cx.notify();
                    }));
                if shelf.special == 0 {
                    d = d.child(
                        click(
                            format!("contents-{n}"),
                            rect(w - 132., y - 20., 132., 38.)
                                .rounded(px(9.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(7.))
                                .child(icon("plus", 16., SOFT))
                                .child(font("Выбрать игры", 14., MED, SOFT)),
                            A::Show(D::FolderContents(n)),
                            cx,
                        )
                        .hover(|el| el.bg(rgb(HOVER))),
                    );
                    let name = shelf.name.clone();
                    header = header
                        .on_drag(n, move |_, _, _, cx| {
                            cx.new(|_| DragPreview {
                                key: "",
                                text: name.clone(),
                            })
                        })
                        .drag_over::<usize>(|s, _, _, _| s.bg(rgb(0x47433d)))
                        .on_drop(cx.listener(move |a, src: &usize, _, cx| {
                            a.act(A::Ui(Cmd::MoveShelf(*src, n as isize - *src as isize)), cx)
                        }));
                }
                d = d.child(header);
            }
            y += 38.;
            if open <= 0. {
                continue;
            }
            let space = if items.is_empty() {
                68.
            } else {
                step * items.len().div_ceil(cols) as f32 + if self.list { 23. } else { 14. }
            };
            let revealed = (space * open).round();
            if y + revealed < self.scroll - 55. || y > self.scroll + h + 85. {
                y += revealed;
                continue;
            }
            let mut body = rect(0., y, w, revealed)
                .id(("folder-body", n))
                .when(open < 1., |el| el.overflow_hidden().opacity(open.sqrt()));
            if items.is_empty() {
                body = body.child(
                    rect(0., 0., w, 53.)
                        .rounded(px(10.))
                        .bg(rgb(0x212121))
                        .child(label(
                            16.,
                            26.,
                            w - 32.,
                            "Перетащите игру сюда или нажмите «Выбрать игры»",
                            14.,
                            REG,
                            MUTED,
                        ))
                        .drag_over::<DragGame>(|s, _, _, _| s.bg(rgb(0x454239)))
                        .on_drop(cx.listener(move |a, g: &DragGame, _, cx| {
                            a.drop_game(g.src, g.id, n, None);
                            cx.notify();
                        })),
                );
            }
            for (k, &i) in items.iter().enumerate() {
                let row = y + step * (k / cols) as f32;
                if row >= y + revealed {
                    break;
                }
                if row + step < self.scroll - 20. || row > h + self.scroll + 85. {
                    continue;
                }
                let x = (cw + gap) * (k % cols) as f32;
                // The same game may be in several folders. Pin its shelf at
                // pickup, then resolve the actual slot after a resize or feed update.
                if let Some(f) = self
                    .studio
                    .flight
                    .filter(|f| f.old == P::Games && f.game == i && f.from[0] >= 0.)
                {
                    let bounds = if self.list {
                        [10., row + 6., 44., 66.]
                    } else {
                        [x, row, cw, (cw * 1.5).round()]
                    };
                    let selected = self.studio.picked_shelf.get().map_or_else(
                        || {
                            (bounds[0] - f.from[0]).abs() < 0.5
                                && (bounds[1] - f.from[1] - f.offset).abs() < 0.5
                        },
                        |picked| picked == n,
                    );
                    if selected {
                        self.studio.picked_shelf.set(Some(n));
                        self.studio.landing.set(Some(bounds));
                    }
                }
                let game = &self.games[i];
                let key = game.key;
                let title = game.title.clone();
                let button = if self.list {
                    self.row_button(i, row, w, false, cx).top(px(row - y))
                } else {
                    self.card_button(i, x, row, cw, cx)
                };
                let area = button
                    .on_drag(DragGame { src: n, id: i }, move |_, _, _, cx| {
                        cx.new(|_| DragPreview {
                            key,
                            text: title.clone(),
                        })
                    })
                    .drag_over::<DragGame>(|s, _, _, _| {
                        s.border_2().border_color(rgb(WHITE)).bg(rgba(0xffffff18))
                    })
                    .on_drop(cx.listener(move |a, drag: &DragGame, _, cx| {
                        a.drop_game(drag.src, drag.id, n, Some(i));
                        cx.notify();
                    }));
                body = if self.list {
                    body.child(area)
                } else {
                    body.child(rect(x, row - y, cw, step - 9.).child(area))
                };
            }
            d = d.child(body);
            y += revealed;
        }
        (d, y + 32.)
    }

    fn sheet(&self, w: f32, h: f32, sh: f32, content: Div, cx: &mut Cx) -> Div {
        rect(0., 0., w, h)
            .child(
                click(
                    "outside",
                    rect(0., 0., w, h).bg(rgba(0x000000a6)).occlude(),
                    A::Dismiss,
                    cx,
                )
                .cursor_default(),
            )
            .child(
                panel((w - 480.) / 2., (h - sh) / 2., 480., sh, 18.)
                    .occlude()
                    .child(content)
                    .child(round("close-sheet", 425., 18., 35., "x", A::Dismiss, cx)),
            )
    }
    pub(super) fn folder_contents(&self, n: usize, w: f32, h: f32, cx: &mut Cx) -> Div {
        let Some(shelf) = self.studio.shelves.get(n).filter(|s| s.special == 0) else {
            return div();
        };
        let mut ids: Vec<_> = self
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| self.visible(g))
            .map(|(i, _)| i)
            .collect();
        ids.sort_by_cached_key(|&i| self.games[i].title.to_lowercase());
        let selected = ids.iter().filter(|id| shelf.items.contains(id)).count();
        let height = (h - 70.).clamp(270., 615.);
        let mut rows = div()
            .id(("folder-members", n))
            .absolute()
            .top(px(95.))
            .left(px(22.))
            .w(px(436.))
            .h(px(height - 174.))
            .overflow_y_scroll();
        for i in ids {
            let g = &self.games[i];
            let checked = shelf.items.contains(&i);
            let line = div()
                .relative()
                .w(px(434.))
                .h(px(46.))
                .mb(px(4.))
                .rounded(px(9.))
                .bg(rgb(if checked { 0x363636 } else { 0x262626 }))
                .child(glyph(14., 23., g.store.icon(), 17., SOFT))
                .child(label(44., 23., 340., g.title.clone(), 15., MED, WHITE))
                .child(glyph(
                    397.,
                    23.,
                    if checked { "check" } else { "plus" },
                    17.,
                    if checked { GREEN } else { MUTED },
                ));
            rows = rows.child(
                click(
                    format!("folder-member-{i}"),
                    line,
                    A::Ui(Cmd::Member(n, i)),
                    cx,
                )
                .hover(|s| s.bg(rgb(0x414141))),
            );
        }
        let content = rect(0., 0., 480., height)
            .child(label(24., 34., 383., shelf.name.clone(), 22., BOLD, WHITE))
            .child(label(
                24.,
                68.,
                430.,
                format!("В папке  ·  {selected}"),
                14.,
                MED,
                SOFT,
            ))
            .child(rows)
            .child(btn(
                "done-editing",
                22.,
                height - 62.,
                436.,
                41.,
                "Готово",
                "check",
                A::Dismiss,
                cx,
            ));
        self.sheet(w, h, height, content, cx)
    }
    pub(super) fn albums(&self, i: usize, w: f32, h: f32, cx: &mut Cx) -> Div {
        let mut content = rect(0., 0., 480., h.min(540.))
            .child(label(25., 34., 375., "Мои папки", 22., BOLD, WHITE))
            .child(label(
                25.,
                75.,
                415.,
                self.games[i].title.clone(),
                16.,
                MED,
                SOFT,
            ));
        let mut rows = div()
            .id("album-list")
            .absolute()
            .top(px(103.))
            .left(px(24.))
            .w(px(432.))
            .overflow_y_scroll();
        let mut y: f32 = 0.;
        for (n, s) in self
            .studio
            .shelves
            .iter()
            .enumerate()
            .filter(|(_, s)| s.special <= 1)
        {
            let yes = if s.special == 1 {
                self.games[i].favorite
            } else {
                s.items.contains(&i)
            };
            rows = rows.child(
                click(
                    format!("album{n}"),
                    div()
                        .w(px(430.))
                        .h(px(45.))
                        .mb(px(7.))
                        .relative()
                        .rounded(px(10.))
                        .bg(rgb(if yes { 0x404040 } else { 0x2d2d2d }))
                        .child(label(15., 22., 360., s.name.clone(), 15., MED, WHITE))
                        .child(glyph(
                            393.,
                            22.,
                            if yes { "check" } else { "plus" },
                            18.,
                            SOFT,
                        )),
                    A::Ui(Cmd::Member(n, i)),
                    cx,
                )
                .hover(|s| s.bg(rgb(0x4a4a4a))),
            );
            y += 52.;
        }
        let visible = y.min((h - 240.).clamp(104., 468.));
        let y = 103. + visible;
        content = content.child(rows.h(px(visible))).child(btn(
            "finish",
            24.,
            y + 6.,
            430.,
            42.,
            "Готово",
            "",
            A::Dismiss,
            cx,
        ));
        self.sheet(w, h, y + 70., content, cx)
    }
    pub(super) fn create_shelf(&self, w: f32, h: f32, cx: &mut Cx) -> Div {
        let content = rect(0., 0., 480., 220.)
            .child(label(24., 35., 380., "Новая папка", 22., BOLD, WHITE))
            .child(
                panel(23., 80., 432., 49., 10.)
                    .border_color(rgb(MUTED))
                    .child(label(
                        14.,
                        24.,
                        398.,
                        if self.input.is_empty() {
                            "Название папки".into()
                        } else {
                            format!("{}│", self.input)
                        },
                        16.,
                        MED,
                        WHITE,
                    )),
            )
            .child(btn(
                "submit-shelf",
                23.,
                154.,
                432.,
                45.,
                "Создать",
                "plus",
                A::Ui(Cmd::Create),
                cx,
            ));
        self.sheet(w, h, 224., content, cx)
    }
    pub(super) fn trophy_view(&self, i: usize, n: usize, w: f32, h: f32, cx: &mut Cx) -> Div {
        let g = &self.games[i];
        let (name, caption, art) = if self.demo {
            (
                steam_data::achievements(g.key)[n].to_string(),
                if n < 4 {
                    "Получено".to_owned()
                } else {
                    "Ещё не получено".to_owned()
                },
                img(format!("{}/badge{n}.jpg", g.key)),
            )
        } else {
            let award = &g.awards[n];
            (
                award.name.clone(),
                format!(
                    "{} · {}",
                    if award.earned {
                        "Получено"
                    } else {
                        "Не получено"
                    },
                    award.description
                ),
                award
                    .image
                    .clone()
                    .map(img)
                    .unwrap_or_else(|| img("icons/trophy.svg")),
            )
        };
        let content = rect(0., 0., 480., 250.)
            .child(label(24., 35., 388., g.title.clone(), 19., MED, WHITE))
            .child(
                art::framed(art, 86., 86., 12.)
                    .absolute()
                    .left(px(24.))
                    .top(px(75.)),
            )
            .child(label(129., 90., 321., name, 17., BOLD, WHITE))
            .child(
                rect(129., 109., 316., 78.)
                    .overflow_hidden()
                    .text_size(px(14.))
                    .line_height(px(19.))
                    .text_color(rgb(SOFT))
                    .child(display_text(caption)),
            )
            .child(btn(
                "achievements",
                24.,
                192.,
                431.,
                43.,
                "Все достижения в Steam",
                "steam",
                A::Ui(Cmd::Link(g.steam, Link::Achievements)),
                cx,
            ));
        self.sheet(w, h, 260., content, cx)
    }
}
