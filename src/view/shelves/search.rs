use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Platform(Store),
    Installed,
    Favorite,
    Unplayed,
    Controller,
    Folder,
}

// Keep the shortcuts shown in the library and the accepted search terms together.
const SHORTCUTS: [(Tag, &str, &str, f32); 8] = [
    (Tag::Platform(Store::Steam), "#steam", "Steam", 76.),
    (Tag::Platform(Store::Epic), "#epic", "Epic", 64.),
    (Tag::Platform(Store::Local), "#локальные", "Локальные", 108.),
    (Tag::Installed, "#установлено", "Установлены", 124.),
    (Tag::Favorite, "#избранное", "Избранное", 108.),
    (Tag::Unplayed, "#неиграно", "Не играли", 100.),
    (Tag::Controller, "#геймпад", "Геймпад", 94.),
    (Tag::Folder, "#папка:", "Папка…", 88.),
];

fn tag(word: &str) -> Option<Tag> {
    if !word.starts_with('#') {
        return None;
    }
    let word = word.to_lowercase();
    SHORTCUTS.iter().find_map(|&(tag, key, _, _)| {
        (word == key || tag == Tag::Folder && word.starts_with(key)).then_some(tag)
    })
}

#[derive(Default)]
pub(super) struct Query {
    pub(super) title: String,
    tags: Vec<Tag>,
    folders: Vec<String>,
}

impl Query {
    pub(super) fn parse(text: &str) -> Self {
        let mut query = Self::default();
        for word in text.split_whitespace() {
            if let Some(t) = tag(word) {
                if !query.tags.contains(&t) {
                    query.tags.push(t);
                }
                if let (Tag::Folder, Some((_, name))) = (t, word.split_once(':')) {
                    let name = name.replace('_', " ").to_lowercase();
                    if !name.is_empty() {
                        query.folders.push(name);
                    }
                }
            } else {
                if !query.title.is_empty() {
                    query.title.push(' ');
                }
                query.title.push_str(word);
            }
        }
        query
    }

    fn folder_members(&self, app: &Launcher) -> Option<Vec<bool>> {
        if self.folders.is_empty() {
            return None;
        }
        // Resolve shelf names once, including collapsed folders. Avoid scanning every
        // shelf's entire contents for each game in a large library.
        let mut members = vec![false; app.games.len()];
        for shelf in app.studio.shelves.iter().filter(|s| s.special == 0) {
            let name = shelf.name.replace('_', " ").to_lowercase();
            if self.folders.iter().any(|key| name.contains(key)) {
                for &i in &shelf.items {
                    if let Some(member) = members.get_mut(i) {
                        *member = true;
                    }
                }
            }
        }
        Some(members)
    }

    pub(super) fn heading(&self) -> String {
        if !self.title.is_empty() {
            format!("Поиск «{}»", self.title)
        } else if !self.folders.is_empty() {
            format!("В папках · {}", self.folders.join(", "))
        } else {
            "Результаты".into()
        }
    }
}

fn toggle(text: &str, selected: Tag, token: &str) -> Option<String> {
    let next = if text.split_whitespace().any(|w| tag(w) == Some(selected)) {
        text.split_inclusive(char::is_whitespace)
            .filter(|w| tag(w.trim()) != Some(selected))
            .collect::<String>()
            .trim_start()
            .to_owned()
    } else if selected == Tag::Folder {
        format!("{} {token}", text.trim_end())
            .trim_start()
            .to_owned()
    } else {
        format!("{token} {text}")
    };
    // Same character budget as typing and pasting. Never truncate the title.
    (next.chars().count() <= 64).then_some(next)
}

fn complete_folder(text: &str, name: &str) -> Option<String> {
    let word = text.rsplit(char::is_whitespace).next()?;
    if tag(word) != Some(Tag::Folder) {
        return None;
    }
    let prefix = text.strip_suffix(word)?.to_owned() + word.split_once(':')?.0;
    let next = format!("{prefix}:{} ", name.replace(' ', "_"));
    (next.chars().count() <= 64).then_some(next)
}

fn clear_title(text: &str) -> String {
    let mut next = String::new();
    for word in text.split_whitespace().filter(|w| tag(w).is_some()) {
        next.push_str(word);
        next.push(' ');
    }
    if next.ends_with(": ") {
        next.pop();
    }
    next
}

impl Launcher {
    fn apply_search(&mut self, next: Option<String>, cx: &mut Cx) {
        cx.stop_propagation();
        if let Some(next) = next {
            self.query = next;
            self.editing = true;
            self.select_all = false;
            self.target = 0.;
            self.scroll = 0.;
        } else {
            self.notice("Сократите запрос, чтобы добавить условие.");
        }
        cx.notify();
    }

    pub(crate) fn results(&self) -> Vec<usize> {
        self.library_matches(&Query::parse(&self.query))
    }

    pub(super) fn library_matches(&self, query: &Query) -> Vec<usize> {
        let installed = self.installed || query.tags.contains(&Tag::Installed);
        let favorites = self.studio.only_favorites || query.tags.contains(&Tag::Favorite);
        let unplayed = query.tags.contains(&Tag::Unplayed);
        let controller = query.tags.contains(&Tag::Controller);
        let members = query.folder_members(self);
        let platforms: Vec<_> = query
            .tags
            .iter()
            .filter_map(|t| match t {
                Tag::Platform(store) => Some(*store),
                _ => None,
            })
            .collect();
        let mut ids: Vec<_> = self
            .games
            .iter()
            .enumerate()
            .filter(|&(i, g)| {
                self.visible(g)
                    && (!favorites || g.favorite)
                    && (!unplayed || g.time == 0 && g.recent == 0 && g.stamp == 0)
                    && members.as_ref().is_none_or(|m| m[i])
                    // A merged title may only be installed on one platform.
                    && (if platforms.is_empty() {
                        g.available(self.filter, installed)
                    } else {
                        platforms.iter().any(|&store| {
                            self.filter.is_none_or(|f| f == store)
                                && g.available(Some(store), installed)
                        })
                    })
                    && (!controller || self.couch_controller(i) == Some(true))
            })
            .map(|(i, _)| i)
            .collect();
        if !query.title.is_empty() {
            let mut scored: Vec<_> = ids
                .into_iter()
                .map(|i| (i, self.games[i].score(&query.title, true)))
                .filter(|(_, score)| *score >= 76)
                .collect();
            scored.sort_by_key(|&(_, score)| std::cmp::Reverse(score));
            ids = scored.into_iter().map(|(i, _)| i).collect();
        }
        match self.sort {
            1 => ids.sort_by_cached_key(|&i| self.games[i].title.to_lowercase()),
            2 => ids.sort_by_key(|&i| std::cmp::Reverse(self.games[i].time)),
            _ if query.title.is_empty()
                && (self.list
                    || self.studio.flat
                    || self.filter.is_some()
                    || installed
                    || favorites
                    || !query.tags.is_empty()) =>
            {
                let special = if favorites { 1 } else { 2 };
                if let Some(shelf) = self.studio.shelves.iter().find(|s| s.special == special) {
                    let mut rank = vec![usize::MAX; self.games.len()];
                    for (n, &i) in shelf.items.iter().enumerate() {
                        if let Some(slot) = rank.get_mut(i) {
                            *slot = n;
                        }
                    }
                    ids.sort_by_key(|&i| rank[i]);
                }
            }
            _ => {}
        }
        ids
    }

    pub(super) fn quick_search(
        &self,
        mut d: Div,
        w: f32,
        query: &Query,
        cx: &mut Cx,
    ) -> (Div, f32) {
        if !self.editing && query.tags.is_empty() {
            return (d, 0.);
        }
        let mut x = 0.;
        let mut y = 177.;
        for (t, token, title, width) in SHORTCUTS {
            if x + width > w && x > 0. {
                x = 0.;
                y += 38.;
            }
            let active = query.tags.contains(&t);
            let button = rect(x, y, width, 31.)
                .id(token)
                .rounded(px(9.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .bg(rgb(if active { 0xeeeeee } else { 0x272727 }))
                .cursor_pointer()
                .hover(move |el| el.bg(rgb(if active { WHITE } else { 0x393939 })))
                .active(|el| el.opacity(0.75))
                .child(font(title, 13., MED, if active { BG } else { SOFT }))
                .when(active, |el| el.child(icon("x", 13., BG)))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.apply_search(toggle(&app.query, t, token), cx);
                }));
            d = d.child(button);
            x += width + 7.;
        }
        let last = self
            .query
            .rsplit(char::is_whitespace)
            .next()
            .unwrap_or_default();
        let picking_folder = tag(last) == Some(Tag::Folder);
        if !query.title.is_empty() && (picking_folder || self.query.chars().count() >= 56) {
            y += 38.;
            d = d.child(
                rect(0., y, 168., 31.)
                    .id("clear-title-only")
                    .rounded(px(9.))
                    .child(label(12., 15., 150., "Очистить название", 13., MED, WHITE))
                    .bg(rgb(HOVER))
                    .cursor_pointer()
                    .hover(|el| el.bg(rgb(0x414141)))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.apply_search(Some(clear_title(&app.query)), cx);
                    })),
            );
        }
        if picking_folder {
            y += 38.;
            let key = last
                .split_once(':')
                .map_or("", |v| v.1)
                .replace('_', " ")
                .to_lowercase();
            d = d.child(label(
                0.,
                y + 15.,
                187.,
                "Введите название папки",
                13.,
                REG,
                MUTED,
            ));
            let mut left = 194.;
            for (i, shelf) in self.studio.shelves.iter().enumerate() {
                if left + 90. > w {
                    break;
                }
                if shelf.special != 0 || !shelf.name.replace('_', " ").to_lowercase().contains(&key)
                {
                    continue;
                }
                let width = (shelf.name.chars().count() as f32 * 8. + 44.)
                    .min(194.)
                    .min(w - left);
                let name = shelf.name.clone();
                d = d.child(
                    rect(left, y, width, 31.)
                        .id(("search-in-folder", i))
                        .rounded(px(9.))
                        .bg(rgb(HOVER))
                        .cursor_pointer()
                        .hover(|el| el.bg(rgb(0x414141)))
                        .child(glyph(9., 15., "folder", 15., SOFT))
                        .child(label(31., 15., width - 38., name.clone(), 13., MED, WHITE))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.apply_search(complete_folder(&app.query, &name), cx);
                        })),
                );
                left += width + 7.;
            }
        } else if query.tags.contains(&Tag::Controller) {
            y += 27.;
            d = d.child(label(
                0.,
                y + 23.,
                w,
                "Только игры с подтверждённой поддержкой геймпада",
                13.,
                REG,
                MUTED,
            ));
        }
        (d, y + 31. - 160.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;

    #[test]
    fn picking_a_folder_and_replacing_a_full_title_preserves_the_other_conditions() {
        let complete = complete_folder("#steam RDR 2 #папка:сю", "Сюжетные игры").unwrap();
        assert_eq!(complete, "#steam RDR 2 #папка:Сюжетные_игры ");
        assert_eq!(Query::parse(&complete).folders, vec!["сюжетные игры"]);
        let full = format!("{}{}", complete, "я".repeat(64 - complete.chars().count()));
        assert_eq!(clear_title(&full), "#steam #папка:Сюжетные_игры ");
        let long = format!("{} #папка:", "я".repeat(56));
        assert!(complete_folder(&long, "Сюжетные игры").is_none());
        assert_eq!(clear_title(&long), "#папка:");
        assert_eq!(
            complete_folder(&clear_title(&long), "Кооп").unwrap(),
            "#папка:Кооп "
        );
    }

    #[test]
    fn shortcuts_preserve_titles_and_char_limits() {
        let query = Query::parse("Kingdom Come: #STEAM Deliverance II #1");
        assert_eq!(query.title, "Kingdom Come: Deliverance II #1");
        assert!(query.tags.contains(&Tag::Platform(Store::Steam)));
        let text = toggle("Red Dead", Tag::Favorite, "#избранное").unwrap();
        assert_eq!(
            toggle(&text, Tag::Favorite, "#избранное").unwrap(),
            "Red Dead"
        );
        let text = toggle("Red Dead", Tag::Folder, "#папка:").unwrap();
        assert_eq!(text, "Red Dead #папка:");
        assert_eq!(Query::parse(&text).title, "Red Dead");
        assert_eq!(
            toggle("#ПАПКА:сюжетные Red Dead", Tag::Folder, "#папка:").unwrap(),
            "Red Dead"
        );
        assert!(toggle(&"я".repeat(64), Tag::Favorite, "#избранное").is_none());
    }

    #[gpui::test]
    fn alias_folder_and_visibility_apply_to_both_panes(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.rt.prefs.top_nav = true;
            a.rt.prefs.hide_browser = false;
            let i = a.index("rdr2");
            a.query = "#ПАПКА:сюжетные_игры #epic #избранное RDR 2".into();
            let rows = a.library_rows();
            assert_eq!(rows.ids, vec![i]);
            assert_eq!(a.results(), rows.ids);
            assert!(rows.groups.iter().any(|ids| ids == &[i]));
            a.query = "#папка:кооп RDR 2".into();
            assert!(a.results().is_empty());
            a.rt.prefs.hidden.insert(a.games[i].uid.clone());
            a.query = "#папка:сюжет #избранное RDR 2".into();
            assert!(a.results().is_empty());
        });
    }

    #[gpui::test]
    fn platform_and_install_must_match_the_same_source(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.games.truncate(1);
            a.games[0].sources = vec![
                Launch {
                    target: Target::Steam(42),
                    dir: Default::default(),
                    bytes: 0,
                },
                Launch {
                    target: Target::Epic("item".into()),
                    dir: "games".into(),
                    bytes: 10,
                },
            ];
            a.query = "#steam #установлено".into();
            assert!(a.results().is_empty());
            a.query = "#steam #epic #установлено".into();
            assert_eq!(a.results(), vec![0]);
            a.filter = Some(Store::Steam);
            assert!(a.results().is_empty());
            a.query = "#epic".into();
            assert!(a.results().is_empty());
            a.filter = Some(Store::Epic);
            a.installed = true;
            assert_eq!(a.results(), vec![0]);
        });
    }

    #[gpui::test]
    fn controller_and_play_history_require_evidence(cx: &mut gpui::TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.games.truncate(1);
            a.games[0].steam = 42;
            a.query = "#геймпад".into();
            assert!(a.results().is_empty());
            a.rt.controller_support.insert(42, Some(false));
            assert!(a.results().is_empty());
            a.rt.controller_support.insert(42, Some(true));
            assert_eq!(a.results(), vec![0]);
            a.query.push_str(" #неиграно");
            assert!(a.results().is_empty());
            a.games[0].time = 0;
            assert_eq!(a.results(), vec![0]);
            a.games[0].stamp = 1;
            assert!(a.results().is_empty());
        });
    }
}
