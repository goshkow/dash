use super::*;
use GameAction as G;

type MenuRow = (&'static str, &'static str, A);

pub(super) fn contextual(button: Button, i: usize, cx: &mut Cx) -> Button {
    button.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |a, e: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            a.studio.menu_at = (e.position.x.into(), e.position.y.into());
            a.studio.menu_more = false;
            a.studio.hover = None;
            a.act(A::Show(D::Context(i)), cx);
        }),
    )
}

impl Launcher {
    pub(super) fn game_folders(&self, i: usize) -> Vec<(usize, A)> {
        let Some(g) = self.games.get(i) else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for (n, source) in g.sources.iter().enumerate() {
            if source.dir.as_os_str().is_empty()
                || self.page == P::Storage
                    && self.disk != '*'
                    && library::drive(&source.dir) != self.disk
                || g.sources[..n].iter().any(|other| other.dir == source.dir)
            {
                continue;
            }
            if let Some(action) = self.install_folder_action(i, n) {
                rows.push((n, action));
            }
        }
        rows
    }

    pub(super) fn folder_shortcut(&self, i: usize) -> Option<A> {
        match self.game_folders(i).as_slice() {
            [] => None,
            [(_, action)] => Some(*action),
            _ => Some(A::Show(D::GameFolders(i))),
        }
    }

    fn game_shortcuts(&self, i: usize) -> Vec<MenuRow> {
        let game = &self.games[i];
        let mut rows = Vec::new();
        if self.page != P::Game(i) || game.owned && self.on_store_product(i) {
            rows.push(("Страница игры", "info", A::Ui(Cmd::Game(i, G::Details))));
        } else if game.owned && self.stores(i) != (0, false) {
            rows.push(("Страница в магазине", "bag", A::Ui(Cmd::ProductDetails(i))));
        }
        if self.visible(game) {
            if !game.sources.is_empty() {
                let scope = if game.sources.len() == 1 {
                    self.play_scope(i, 0)
                } else {
                    None
                };
                rows.push((
                    "Свойства",
                    "gear",
                    A::Ui(Cmd::Game(i, G::Properties(scope))),
                ));
            }
            rows.push((
                "Оформление",
                "camera",
                A::Artwork(crate::artwork::Edit::Open(i)),
            ));
            if let Some(action) = self.folder_shortcut(i) {
                rows.push(("Открыть папку", "folder", action));
            }
        }
        rows
    }

    pub(super) fn manage_rows(&self, i: usize) -> Vec<MenuRow> {
        let g = &self.games[i];
        let mut rows = self.game_shortcuts(i);
        rows.push((
            if g.favorite {
                "Убрать из избранного"
            } else {
                "В избранное"
            },
            if g.favorite { "heart_on" } else { "heart" },
            A::Favorite(i),
        ));
        if self.visible(g)
            && (self.page != P::Storage || self.disk == '*' || self.disk == g.drive)
            && !self.game_in_use(g)
            && !self.rt.starting.contains(&g.uid)
            && self.transfer_for(g).is_none()
        {
            if !g.installed() {
                rows.push((
                    "Установить игру",
                    "download",
                    A::Ui(Cmd::Game(i, G::Launch)),
                ));
            } else {
                if self.demo || g.store != Store::Local && !self.destinations(i).is_empty() {
                    rows.push(("Перенести игру", "disk", A::Show(D::Move(i))));
                }
                rows.push((
                    if g.store == Store::Local {
                        "Убрать ярлык"
                    } else {
                        "Удалить с диска"
                    },
                    "bin",
                    A::Show(D::Delete(i)),
                ));
            }
        }
        rows
    }

    pub(super) fn context_menu(&self, i: usize, w: f32, h: f32, cx: &mut Cx) -> Div {
        let g = &self.games[i];
        let pending = self.rt.starting.contains(&g.uid);
        let repair = self.damaged_store_copy(g);
        let private = self.rt.prefs.private.contains(&g.uid);
        let action = |a| A::Ui(Cmd::Game(i, a));
        let mut rows = vec![];
        if pending {
            if self.rt.pending.contains_key(&g.uid) {
                rows.push(("Отменить запуск", "x", action(G::Cancel)));
            }
        } else if let Some(index) = self.transfer_for(g) {
            let t = &self.rt.transfers[index];
            let (name, icon) = self.rt.transfer_command(t);
            rows.push((
                name,
                icon,
                A::Ui(Cmd::Transfer(self.rt.transfer_key(index))),
            ));
        } else if repair {
            if !self.game_in_use(g) {
                if let super::home::GameAccess::Repair(ticket) = self.game_access(g) {
                    rows.push((
                        "Проверить файлы",
                        "check",
                        A::Ui(Cmd::RepairCopy(i, ticket)),
                    ));
                }
            }
        } else if !self.is_playing(g) {
            rows.push((
                if !g.owned {
                    "В магазин"
                } else if g.installed() {
                    "Играть"
                } else {
                    "Установить"
                },
                if g.installed() { "play" } else { "download" },
                action(G::Launch),
            ));
        }
        if g.sources
            .first()
            .is_some_and(|s| self.rt.owners(&s.target).len() > 1)
        {
            rows.push(("Выбрать аккаунт", "person", A::Ui(Cmd::SelectOwner(i))));
        }
        rows.extend(self.game_shortcuts(i));
        if g.installed()
            && !self.is_playing(g)
            && self.transfer_for(g).is_none()
            && g.sources
                .first()
                .is_some_and(|s| self.account_owns(&s.target))
        {
            if !repair {
                rows.push(("Проверить файлы", "check", A::Ui(Cmd::Repair(i))));
            }
            if !self.destinations(i).is_empty() {
                rows.push(("Перенести игру", "disk", A::Show(D::InstallDisk(i))));
            }
        }
        if g.owned {
            rows.push((
                if g.favorite {
                    "Убрать из избранного"
                } else {
                    "В избранное"
                },
                if g.favorite { "heart_on" } else { "heart" },
                A::Favorite(i),
            ));
            rows.push(("Папки", "folder", A::Show(D::Albums(i))));
            rows.push(("Скрыть из библиотеки", "eye-off", action(G::Hide)));
            rows.push((
                if private {
                    "Показывать активность"
                } else {
                    "Приватная в DASH"
                },
                if private { "check" } else { "lock" },
                action(G::Private),
            ));
            if g.installed() && !pending && !self.game_in_use(g) && self.transfer_for(g).is_none() {
                rows.push((
                    if g.store == Store::Local {
                        "Убрать ярлык"
                    } else {
                        "Удалить игру"
                    },
                    "bin",
                    A::Show(D::Delete(i)),
                ));
            }
        }
        let (mx, my) = self.studio.menu_at;
        let width = 258.;
        let step = ((h - 56.) / rows.len() as f32).min(37.);
        let height = rows.len() as f32 * step + 16.;
        let (x, y) = (
            mx.clamp(8., (w - width - 8.).max(8.)),
            my.clamp(32., (h - height - 8.).max(32.)),
        );
        let offset = 6. * (1. - self.popup_opacity());
        let mut menu = panel(x, y + offset, width, height, 16.)
            .occlude()
            .bg(rgb(0x252525))
            .border_color(rgba(0xffffff16))
            .shadow_lg();
        let mut group_y = y;
        for (n, (title, ic, cmd)) in rows.into_iter().enumerate() {
            let group = matches!(cmd, A::Show(D::Albums(_)));
            let active = group && self.studio.menu_more;
            let primary = n == 0 && !self.is_playing(g);
            let col = if primary {
                BG
            } else if ic == "bin" {
                0xffaaaa
            } else {
                WHITE
            };
            let top = 7. + n as f32 * step;
            if group {
                group_y += top;
            }
            let mid = (step - 2.) / 2.;
            let row = rect(7., top, width - 16., step - 2.)
                .rounded(px(9.))
                .bg(rgb(if primary {
                    WHITE
                } else if active {
                    0x393939
                } else {
                    0x252525
                }))
                .child(glyph(11., mid, ic, 17., col))
                .child(label(39., mid, width - 68., title, 14., MED, col))
                .when(group, |el| {
                    el.child(glyph(width - 44., mid, "right", 16., SOFT))
                });
            let id = match cmd {
                A::Ui(Cmd::RepairCopy(_, ticket)) => format!("menu-repair-{i}-{ticket}"),
                _ => format!("menu-{n}"),
            };
            menu = menu.child(
                click(id, row, cmd, cx)
                    .on_hover(cx.listener(move |a, inside: &bool, _, cx| {
                        if *inside && a.studio.menu_more != group {
                            a.studio.menu_more = group;
                            cx.notify();
                        }
                    }))
                    .hover(move |e| e.bg(rgb(if primary { 0xdddddd } else { 0x393939 }))),
            );
        }
        let mut layer = rect(0., 0., w, h)
            .child(
                click("dismiss-menu", rect(0., 0., w, h).occlude(), A::Dismiss, cx)
                    .cursor_default()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|app, _, _, cx| app.act(A::Dismiss, cx)),
                    ),
            )
            .child(menu);
        if self.studio.menu_more {
            let shelves: Vec<_> = self
                .studio
                .shelves
                .iter()
                .enumerate()
                .filter(|(_, s)| s.special == 0)
                .collect();
            let sh = ((shelves.len() + 1) as f32 * 38. + 16.)
                .min(h - 56.)
                .min(385.);
            let sx = if x + width + 245. < w {
                x + width - 1.
            } else {
                x - 240.
            };
            let mut list = div()
                .id("context-groups")
                .absolute()
                .left(px(7.))
                .top(px(7.))
                .w(px(226.))
                .h(px(sh - 14.))
                .overflow_y_scroll();
            for (n, s) in shelves {
                let yes = s.items.contains(&i);
                list = list.child(
                    click(
                        format!("context-member-{n}"),
                        div()
                            .relative()
                            .rounded(px(9.))
                            .w(px(224.))
                            .h(px(37.))
                            .mb(px(1.))
                            .child(glyph(9., 18., if yes { "x" } else { "plus" }, 16., SOFT))
                            .child(label(35., 18., 181., s.name.clone(), 14., MED, WHITE)),
                        action(G::Group(n)),
                        cx,
                    )
                    .hover(|el| el.bg(rgb(0x383838))),
                );
            }
            list = list.child(
                click(
                    "create-from-card",
                    div()
                        .relative()
                        .w(px(224.))
                        .h(px(37.))
                        .rounded(px(9.))
                        .child(glyph(9., 18., "plus", 16., WHITE))
                        .child(label(35., 18., 180., "Новая папка", 14., MED, WHITE)),
                    action(G::Create),
                    cx,
                )
                .hover(|s| s.bg(rgb(0x383838))),
            );
            layer = layer.child(
                panel(sx, group_y.min(h - sh - 10.), 241., sh, 14.)
                    .occlude()
                    .shadow_lg()
                    .child(list),
            );
        }
        layer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Launch;
    use ::core::prelude::v1::test;
    use gpui::{point, size, TestAppContext};

    fn copy(target: Target, dir: impl Into<std::path::PathBuf>) -> Launch {
        Launch {
            target,
            dir: dir.into(),
            bytes: 0,
        }
    }

    fn shortcut(a: &Launcher, i: usize, title: &str) -> A {
        a.manage_rows(i)
            .into_iter()
            .find(|r| r.0 == title)
            .unwrap()
            .2
    }

    #[gpui::test]
    fn artwork_shortcut_is_available_without_an_installation(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            let game = &mut a.games[0];
            game.owned = true;
            game.drive = '-';
            game.sources.clear();
            assert!(!game.installed());
            assert!(matches!(
                shortcut(a, 0, "Оформление"),
                A::Artwork(crate::artwork::Edit::Open(0))
            ));
            let has_artwork = |a: &Launcher| {
                a.game_shortcuts(0).iter().any(|row| matches!(row.2, A::Artwork(_)))
            };
            assert!(has_artwork(a));
            a.games[0].owned = false;
            assert!(!has_artwork(a));
            a.games[0].owned = true;
            a.rt.prefs.hidden.insert(a.games[0].uid.clone());
            assert!(!has_artwork(a));
        });
    }

    #[gpui::test]
    fn home_ellipsis_opens_library_and_single_copy_settings(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            a.motion = false;
            a.goto(P::Home);
            let i = a.current();
            a.games[i].owned = true;
            // An empty install directory demotes the fixture below installed games
            // when the first Home frame sorts its selection.
            a.games[i].sources = vec![copy(Target::Steam(42), r"D:\Games\Demo")];
            a.games[i].stamp = u64::MAX;
            assert_eq!(a.current(), i);
            a
        });
        ui.simulate_resize(size(px(1366.), px(768.)));
        ui.run_until_parked();
        let (i, more) = app.read_with(ui, |a, _| {
            let [_, y, _, h] = a.studio.hero;
            let x = super::super::sidebar_width(1366.) + a.studio.pad + 255.;
            (a.current(), point(px(x), px(y + h * 0.742 + 22.)))
        });
        for n in 0..2 {
            ui.simulate_click(more, Default::default());
            let count = app.read_with(ui, |a, _| {
                assert!(a.page == P::Home && a.popup == D::Manage(i));
                let rows = a.manage_rows(i);
                assert!(matches!(
                    rows[1].2,
                    A::Ui(Cmd::Game(_, G::Properties(Some(_))))
                ));
                rows.len()
            });
            let y = (768. - 130. - count as f32 * 52.) / 2. + 128. + n as f32 * 52.;
            ui.simulate_click(point(px(683.), px(y)), Default::default());
            app.update(ui, |a, cx| {
                if n == 0 {
                    assert!(a.popup == D::None && a.page == P::Game(i) && !a.on_store_product(i));
                    a.act(A::Back, cx);
                } else {
                    assert!(matches!(a.popup, D::LaunchOptions(s) if s.game == i && s.source == 0));
                    assert!(a.play_draft.is_some() && a.rt.starting.is_empty());
                }
            });
            ui.run_until_parked();
        }
    }

    #[gpui::test]
    fn library_tile_and_row_ellipses_do_not_activate_the_card(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|_, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            a.motion = false;
            a.rt.prefs.hide_library_news = true;
            a.goto(P::Games);
            a
        });
        ui.simulate_resize(size(px(1520.), px(860.)));
        ui.run_until_parked();
        let left = app.read_with(ui, |a, _| super::super::sidebar_width(1520.) + a.studio.pad);
        for (x, y) in [
            (left + 148., 515.),
            (
                1520. - (left - super::super::sidebar_width(1520.)) - 35.,
                286.,
            ),
        ] {
            ui.simulate_click(point(px(x), px(y)), Default::default());
            app.update(ui, |a, cx| {
                assert!(a.page == P::Games && a.popup == D::Manage(1));
                a.act(A::Back, cx);
                a.act(A::List, cx);
            });
            ui.run_until_parked();
        }
    }

    #[gpui::test]
    fn mixed_page_menu_and_cover_keep_their_origin_after_store_choice(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = true;
            a.games[0].owned = true;
            a.games[0].sources = vec![
                copy(Target::Steam(42), ""),
                copy(Target::Epic("ns:item:game".into()), ""),
            ];
            a.goto(P::Games);
            a.scroll = 218.;
            let before = a.history.len();
            let details = shortcut(a, 0, "Страница игры");
            a.popup = D::Manage(0);
            a.demo = false;
            a.act(details, cx);
            assert!(a.popup == D::Choose(0, false) && a.page == P::Games);
            assert_eq!(a.history.len(), before);
            a.demo = true;
            a.act(A::Back, cx);
            assert!(a.popup == D::None && a.page == P::Games && a.scroll == 218.);
            assert!(a.studio.page_choice.is_none());

            for action in [details, A::Ui(Cmd::Open(0, [48., 156., 186., 280.]))] {
                a.demo = false;
                a.act(action, cx);
                assert!(a.popup == D::Choose(0, false));
                a.demo = true;
                let selected = a.games[0].sources[1].target.clone();
                a.act(A::Ui(Cmd::SelectSource(0, 1, false)), cx);
                assert_eq!(a.games[0].sources[0].target, selected);
                assert!(a.page == P::Game(0) && !a.on_store_product(0));
                assert_eq!(a.history.len(), before + 1);
                assert_eq!(
                    a.history.last().unwrap().2.is_some(),
                    matches!(action, A::Ui(Cmd::Open(..)))
                );
                assert!(a.rt.starting.is_empty() && a.rt.transfers.is_empty());
                a.act(A::Back, cx);
                assert!(a.page == P::Games && a.scroll == 218. && a.target == 218.);
            }

            a.goto(P::Shop);
            assert!(!a.choose_game_page(A::Go(P::Game(0))));
            a.goto(P::Game(0));
            assert!(a.on_store_product(0));
            a.demo = false;
            a.act(details, cx);
            assert!(a.popup == D::Choose(0, false));
            a.demo = true;
            a.act(A::Ui(Cmd::SelectSource(0, 1, false)), cx);
            assert!(a.page == P::Game(0) && !a.on_store_product(0));
            a.scroll = 72.;
            a.act(A::Ui(Cmd::ProductDetails(0)), cx);
            assert!(a.on_store_product(0));
            assert!(!a.choose_game_page(details));
            a.act(details, cx);
            assert!(!a.on_store_product(0) && a.scroll == 72.);
        });
    }

    #[gpui::test]
    fn mixed_page_choice_rejects_stale_profile_and_skips_a_single_source(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.goto(P::Games);
            a.games[0].owned = true;
            a.games[0].sources = vec![copy(Target::Steam(42), "")];
            let details = shortcut(a, 0, "Страница игры");
            assert!(!a.choose_game_page(details));
            a.games[0].sources.push(copy(Target::Epic("ns:item:game".into()), ""));
            for case in 0..3 {
                assert!(a.choose_game_page(details));
                match case {
                    0 => a.rt.profile_key += 1,
                    1 => a.rt.egs.generation += 1,
                    _ => a.games[0].uid.push_str("-other"),
                }
                a.command(Cmd::SelectSource(0, 1, false), cx);
                assert!(a.page == P::Games && a.popup == D::None);
                assert_eq!(a.games[0].sources[0].target, Target::Steam(42));
                assert!(a.rt.prefs.preferred.is_empty());
            }
            a.rt.prefs.preferred.insert(a.games[0].uid.clone(), Target::Steam(42));
            assert!(!a.choose_game_page(details));
        });
    }

    #[gpui::test]
    fn shortcuts_distinguish_store_library_and_copy_selection(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.motion = false;
            a.games[0].owned = true;
            a.games[0].sources = vec![
                copy(Target::Steam(42), ""),
                copy(Target::Epic("second".into()), ""),
            ];
            a.goto(P::Shop);
            a.goto(P::Game(0));
            assert!(a.on_store_product(0));
            a.act(shortcut(a, 0, "Страница игры"), cx);
            assert!(a.page == P::Game(0) && !a.on_store_product(0));
            a.scroll = 72.;
            a.act(shortcut(a, 0, "Страница в магазине"), cx);
            assert!(a.on_store_product(0));
            a.act(shortcut(a, 0, "Страница игры"), cx);
            assert!(!a.on_store_product(0) && a.scroll == 72.);
            a.act(shortcut(a, 0, "Свойства"), cx);
            assert!(a.popup == D::Sources(0) && a.rt.starting.is_empty());
        });
    }

    #[gpui::test]
    fn folders_are_existing_local_directories_bound_to_one_copy_and_profile(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let sub = root.join("game files");
        std::fs::create_dir(&sub).unwrap();
        let file = sub.join("test.exe");
        std::fs::write(&file, []).unwrap();
        app.update(cx, |a, cx| {
            a.games[0].owned = true;
            a.games[0].sources = vec![
                copy(Target::Steam(42), root.join("missing")),
                copy(Target::Steam(43), "https://example.com"),
                copy(Target::Steam(44), &file),
                copy(Target::Steam(45), ".."),
            ];
            assert!(a.folder_shortcut(0).is_none());
            a.games[0]
                .sources
                .push(copy(Target::File(file.clone()), &sub));
            let first = a.folder_shortcut(0).unwrap();
            assert!(matches!(first, A::Ui(Cmd::Game(0, G::Files(4, _)))));
            a.games[0]
                .sources
                .push(copy(Target::Epic("two".into()), root));
            assert!(matches!(
                a.folder_shortcut(0),
                Some(A::Show(D::GameFolders(0)))
            ));
            a.page = P::Storage;
            a.disk = if library::drive(root) == 'C' {
                'D'
            } else {
                'C'
            };
            assert!(a.folder_shortcut(0).is_none());
            a.disk = '*';
            let key = |a: &Launcher| match a.install_folder_action(0, 4) {
                Some(A::Ui(Cmd::Game(_, G::Files(_, key)))) => key,
                _ => panic!("missing folder action"),
            };
            let original = key(a);
            a.rt.profile_key += 1;
            assert_ne!(key(a), original);
            a.rt.profile_key -= 1;
            a.games[0].sources.swap(4, 5);
            assert_ne!(key(a), original);
            // Stale command must never open the folder that moved into this slot.
            a.act(first, cx);
            assert!(a.popup == D::Notice);
        });
    }
}
