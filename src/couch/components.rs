//! Keep controller focus on the same optional package when its size changes.
//! Download planning and validation are shared with the desktop dialog.
use super::*;
use crate::{install::components::Action, library::downloads::bytes};

#[derive(Default)]
pub(crate) struct Panel {
    ticket: u64,
    pub summary: String,
    pub issue: Option<String>,
    pub options: Vec<(bool, String)>,
}

impl Launcher {
    fn couch_plan(&self, i: usize) -> Option<&install::components::Plan> {
        self.games.get(i).filter(|g| !self.hidden(g))?;
        self.install_plan(i)
    }

    // A background response can replace a loading or retry row with an
    // install button without ever changing the popup's game index.
    pub(super) fn couch_components_changed(&self) -> bool {
        let D::Components(i) = self.popup else {
            return false;
        };
        let drawn = self
            .rt
            .couch
            .sheet
            .as_ref()
            .and_then(|s| s.components.as_ref());
        drawn.map(|p| p.ticket) != self.couch_plan(i).map(|p| p.ticket)
    }

    pub(super) fn back_couch_components(&mut self, cx: &mut Cx) -> bool {
        let D::Components(i) = self.popup else {
            return false;
        };
        let Some(slot) = self.couch_plan(i).filter(|p| p.change).map(|p| p.source()) else {
            return false;
        };
        self.rt.couch.sheet = None;
        self.act(A::Dismiss, cx);
        if self.rt.couch.active && self.popup == D::None && self.can_change_components(i, slot) {
            let mut menu = self.couch_game_sheet(i);
            if let Some(n) = menu.choices.iter().position(
                |row| matches!(row.2, Order::ManageComponents(scope) if scope.source == slot),
            ) {
                menu.selected = n;
                self.rt.couch.sheet = Some(menu);
            }
        }
        true
    }

    pub(super) fn couch_components(&self, i: usize) -> Sheet {
        let mut menu = Sheet::new(
            "Состав установки",
            "Состав установки устарел. Выберите игру ещё раз.",
        );
        let Some(plan) = self.couch_plan(i) else {
            return menu;
        };
        let game = &self.games[i];
        menu.bind(i, game);
        if plan.change {
            menu.title = "Компоненты Epic Games".into();
        }
        let command = |action| Cmd::Components(plan.ticket, action);
        let back = |sheet: &mut Sheet| {
            if plan.change {
                sheet.push("back", "Назад к игре", Order::Dismiss);
            } else {
                sheet.action("disk", "Сменить диск", command(Action::Disk));
            }
        };
        let mut panel = Panel {
            ticket: plan.ticket,
            ..Default::default()
        };
        match &plan.data {
            None => {
                menu.title = "Проверяем состав игры".into();
                menu.note = game.title.clone();
                menu.push("back", "Отменить", Order::Dismiss);
            }
            Some(Err(_)) if plan.needs_verification() => {
                menu.title = format!("Компоненты · {}", game.title);
                menu.note = install::Components::VERIFY_NOTICE.into();
                back(&mut menu);
                menu.action("check", "Проверить файлы", command(Action::Verify));
            }
            Some(Err(message)) => {
                menu.note = (*message).into();
                menu.action("refresh", "Повторить", command(Action::Retry));
                back(&mut menu);
            }
            Some(Ok(data)) => {
                let record = data.uses_epic_record();
                if record {
                    menu.title = format!("Компоненты · {}", game.title);
                    menu.note = install::Components::RECORD_NOTICE.into();
                } else {
                    menu.note = game.title.clone();
                }
                let total = data.bytes();
                let required = data.required();
                let free = bytes(plan.free);
                let transfer = data.download_bytes().map(bytes);
                let disk = plan.disk;
                panel.summary = match (data.installed_bytes(), transfer) {
                    (Some(was), _) if !data.changed() => format!(
                        "Диск {disk}   ·   Установлено {}   ·   Свободно {free}",
                        bytes(was)
                    ),
                    (Some(was), network) => {
                        let amount = network
                            .map(|n| format!("Скачать ≈ {n}   ·   "))
                            .unwrap_or_default();
                        format!(
                            "{} → {}   ·   {amount}На {disk} нужно {}   ·   Свободно {free}",
                            bytes(was),
                            bytes(total),
                            bytes(required)
                        )
                    }
                    (None, Some(n)) => format!(
                        "Диск {disk}   ·   Скачать ≈ {n}   ·   На диске {}   ·   Свободно {free}",
                        bytes(total)
                    ),
                    (None, None) => format!(
                        "Диск {disk}   ·   Свободно {free}   ·   Основные файлы {}   ·   Всего {}",
                        bytes(data.base()),
                        bytes(total)
                    ),
                };
                panel.issue = if !data.changed() {
                    None
                } else if !data.valid() {
                    Some(
                        data.error()
                            .unwrap_or("Проверьте выбранные компоненты")
                            .into(),
                    )
                } else if required > plan.free {
                    Some(format!(
                        "Недостаточно места. Не хватает {}",
                        bytes(required - plan.free)
                    ))
                } else {
                    None
                };
                for n in 0..data.tags().len() {
                    let on = data.enabled(n);
                    let delta = data.delta(n);
                    let sign = if on { "−" } else { "+" };
                    let value = if delta == 0 {
                        String::new()
                    } else {
                        format!("{sign}{}", bytes(delta))
                    };
                    panel.options.push((on, value));
                    menu.action("folder", data.label(n), command(Action::Toggle(n)));
                }
                if !panel.options.is_empty() {
                    let all = panel.options.iter().all(|(on, _)| *on);
                    menu.action(
                        "list",
                        if all {
                            "Только основное"
                        } else {
                            "Выбрать всё"
                        },
                        command(Action::All(!all)),
                    );
                }
                back(&mut menu);
                if data.valid() && required <= plan.free {
                    menu.action(
                        if plan.change { "check" } else { "download" },
                        if record {
                            install::Components::RECORD_CONFIRM.into()
                        } else if plan.change {
                            "Применить изменения".into()
                        } else {
                            format!("Установить   ·   {}", bytes(total))
                        },
                        command(Action::Confirm),
                    );
                }
            }
        }
        menu.components = Some(Box::new(panel));
        menu
    }

    #[cfg(any(test, feature = "previews"))]
    fn preview_couch_installed(&mut self, i: usize) {
        let target = Target::Epic("ns:item:Fortnite".into());
        let game = &mut self.games[i];
        game.owned = true;
        game.sources = vec![model::Launch {
            dir: std::path::Path::new(r"D:\DASH Games").join(install::key(&target)),
            target,
            bytes: 47_186_990_270,
        }];
        library::select(game, 0);
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_components(&mut self, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        let i = self.preview_epic_install_game();
        let mut scene = self.snapshot.clone().unwrap_or_default();
        if scene.ends_with("console-components") {
            let suffix = match std::env::var("DASH_PREVIEW_CHANGE").as_deref() {
                Ok("1") => Some("-change"),
                Ok("changed") => Some("-changed"),
                Ok("verify") => Some("-verify"),
                _ => None,
            };
            if let Some(suffix) = suffix {
                self.preview_couch_installed(i);
                scene.push_str(suffix);
            }
        }
        self.toggle_couch(cx);
        if let Some(position) = self
            .rt
            .couch
            .rows
            .iter()
            .position(|row| matches!(row, Entry::Game(index, _) if *index == i))
        {
            self.rt.couch.select(position, false);
        }
        self.preview_components(i, &scene);
        self.couch_sync_popup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn focus_installed(a: &mut Launcher, i: usize, cx: &mut Cx) {
        a.begin_couch(cx);
        a.couch_tab(Tab::Library, cx);
        let tile =
            a.rt.couch
                .rows
                .iter()
                .position(|row| matches!(row, Entry::Game(index, _) if *index == i))
                .unwrap();
        a.rt.couch.select(tile, false);
        a.bind_couch_action();
    }

    fn sheet(a: &Launcher) -> &Sheet {
        a.rt.couch.sheet.as_ref().unwrap()
    }

    fn pick(a: &mut Launcher, cx: &mut Cx, n: usize) {
        let menu = sheet(a);
        let id = menu.id;
        menu.simulate_paint();
        a.couch_sheet_pick(id, Some(n), cx);
    }

    fn action_row(a: &Launcher, action: Action) -> Option<usize> {
        sheet(a).choices.iter().position(
            |row| matches!(row.2, Order::Act(A::Ui(Cmd::Components(_, k))) if k == action),
        )
    }

    fn key(a: &mut Launcher, cx: &mut Cx, key: &'static str, held: bool) {
        a.couch_key(
            &KeyDownEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
                is_held: held,
                prefer_character_input: false,
            },
            cx,
        );
    }

    #[gpui::test]
    fn component_toggles_require_a_fresh_paint_and_keep_keyboard_focus(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.begin_couch(cx);
            let i = a.index("alan-wake");
            a.preview_components(i, "console-components");
            a.couch_sync_popup();
            let first = sheet(a);
            let panel = first.components.as_ref().unwrap();
            assert!(!panel.options.is_empty() && !panel.summary.is_empty());
            let n = panel.options.len().saturating_sub(1);
            let before = panel.options[n].0;
            let old = first.id;
            first.simulate_paint();
            a.couch_sheet_pick(old, Some(n), cx);
            let changed = sheet(a);
            let fresh = changed.id;
            assert_ne!(fresh, old);
            assert_eq!(changed.selected, n);
            assert_ne!(changed.components.as_ref().unwrap().options[n].0, before);
            a.couch_input(Pad::A, cx);
            assert_eq!(sheet(a).id, fresh);
            sheet(a).simulate_paint();
            a.couch_sheet_pick(old, Some(n), cx);
            key(a, cx, "enter", true);
            assert_eq!(sheet(a).id, fresh);
            key(a, cx, "enter", false);
            assert_eq!(sheet(a).components.as_ref().unwrap().options[n].0, before);
            key(a, cx, "pagedown", false);
            assert_eq!(sheet(a).selected + 1, sheet(a).choices.len());
            key(a, cx, "pageup", false);
            assert_eq!(sheet(a).selected, 0);
            key(a, cx, "escape", false);
            assert!(a.rt.couch.active && a.rt.couch.sheet.is_none() && a.popup == D::None);
        });
    }

    #[gpui::test]
    fn bulk_selection_recalculates_size_and_disk_choice_stays_in_big_picture(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.begin_couch(cx);
            let i = a.index("alan-wake");
            a.preview_components(i, "console-components");
            a.couch_sync_popup();
            let size = |a: &Launcher| {
                a.install_plan(i)
                    .unwrap()
                    .data
                    .as_ref()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .bytes()
            };
            let full = size(a);
            let all = sheet(a).components.as_ref().unwrap().options.len();
            pick(a, cx, all);
            assert!(size(a) > 0 && size(a) < full);
            assert!(sheet(a)
                .components
                .as_ref()
                .unwrap()
                .options
                .iter()
                .all(|(on, _)| !on));
            pick(a, cx, all);
            assert_eq!(size(a), full);
            let disk = action_row(a, Action::Disk).unwrap();
            pick(a, cx, disk);
            assert!(a.rt.couch.active && a.popup == D::InstallDisk(i));
            assert!(sheet(a).components.is_none() && a.install_plan(i).is_none());
            a.couch_input(Pad::B, cx);
            assert!(a.popup == D::None && a.rt.couch.sheet.is_none());
        });
    }

    #[gpui::test]
    fn manage_each_installed_copy_and_recheck_its_own_path(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let i = a.index("alan-wake");
            a.preview_couch_installed(i);
            let mut other = a.games[i].sources[0].clone();
            other.dir = r"E:\Epic Games\Fortnite".into();
            a.games[i].sources.push(other);
            focus_installed(a, i, cx);
            let menu = a.couch_game_sheet(i);
            let manage = |row: &(&str, String, Order)| matches!(row.2, Order::ManageComponents(_));
            let n = menu.choices.iter().position(manage).unwrap();
            let other = menu.choices[n+1..].iter().find(|row| manage(row)).expect("second copy");
            let Order::ManageComponents(second_scope) = other.2 else {unreachable!()};
            assert_eq!(second_scope.source, 1);
            assert!(a.current_launch(&menu,second_scope));
            let Order::ManageComponents(scope) = menu.choices[n].2 else {
                unreachable!()
            };
            assert_eq!(scope.source, 0);
            assert!(a.current_launch(&menu, scope));
            a.games[i].sources[0].dir = r"D:\Moved".into();
            assert!(!a.current_launch(&menu, scope));
            a.rt.couch.sheet = Some(menu);
            pick(a, cx, n);
            assert!(a.popup == D::None && a.install_plan(i).is_none());
            a.games[i].sources[0].dir.clear();
            let only_secondary = |a:&Launcher| {
                let menu=a.couch_game_sheet(i);
                let mut rows=menu.choices.iter().filter(|row|manage(row));
                assert!(matches!(rows.next().map(|row| row.2), Some(Order::ManageComponents(scope)) if scope.source == 1));
                assert!(rows.next().is_none());
            };
            only_secondary(a);
            a.games[i].sources[0].dir = r"D:\Steam".into();
            a.games[i].sources[0].target = Target::Steam(42);
            only_secondary(a);
            a.games[i].sources[1].dir.clear();
            assert!(!a.couch_game_sheet(i).choices.iter().any(manage));
        });
    }

    #[gpui::test]
    fn component_confirmation_matches_the_epic_record_and_current_choice(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let i = a.index("alan-wake");
            a.preview_couch_installed(i);
            focus_installed(a, i, cx);
            a.preview_components(i, "console-components-change");
            a.couch_sync_popup();
            let record = a
                .install_plan(i)
                .unwrap()
                .data
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .uses_epic_record();
            assert_eq!(sheet(a).note == install::Components::RECORD_NOTICE, record);
            assert!(action_row(a, Action::Confirm).is_none());
            pick(a, cx, 0);
            let n = action_row(a, Action::Confirm).unwrap();
            assert_eq!(
                sheet(a).choices[n].1,
                if record {
                    "Применить в DASH"
                } else {
                    "Применить изменения"
                }
            );
            assert_eq!(sheet(a).note == install::Components::RECORD_NOTICE, record);
            pick(a, cx, 0);
            assert!(action_row(a, Action::Confirm).is_none());
        });
    }

    #[gpui::test]
    fn changing_components_reuses_files_and_returns_to_game_actions(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let i = a.index("alan-wake");
            a.preview_couch_installed(i);
            focus_installed(a, i, cx);
            for button in [Pad::B, Pad::A] {
                a.preview_components(i, "console-components-change-lowspace");
                a.couch_sync_popup();
                assert!(action_row(a, Action::Confirm).is_none());
                assert!(action_row(a, Action::Disk).is_none());
                let all = sheet(a).components.as_ref().unwrap().options.len();
                // Both texture packs fit when the base files can be reused.
                pick(a, cx, 1);
                let plan = a.install_plan(i).unwrap();
                let data = plan.data.as_ref().unwrap().as_ref().unwrap();
                assert!(data.bytes() > plan.free && data.required() <= plan.free);
                assert!(action_row(a, Action::Confirm).is_some());
                let panel = sheet(a).components.as_ref().unwrap();
                assert!(panel.issue.is_none() && panel.summary.contains(&bytes(data.required())));
                pick(a, cx, all);
                assert!(action_row(a, Action::Confirm).is_none());
                assert!(sheet(a).components.as_ref().unwrap().issue.is_some());
                a.couch_input(Pad::RT, cx);
                assert!(matches!(
                    sheet(a).choices[sheet(a).selected].2,
                    Order::Dismiss
                ));
                sheet(a).simulate_paint();
                a.couch_input(button, cx);
                assert!(a.rt.couch.active && a.popup == D::None && a.install_plan(i).is_none());
                let menu = sheet(a);
                assert!(matches!(
                    menu.choices[menu.selected].2,
                    Order::ManageComponents(scope) if scope.game == i && scope.source == 0
                ));
            }
        });
    }

    #[gpui::test]
    fn epic_verification_is_explicit_and_never_replaces_retry_for_other_errors(
        cx: &mut TestAppContext,
    ) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let i = a.index("alan-wake");
            a.preview_couch_installed(i);
            focus_installed(a, i, cx);
            a.preview_components(i, "console-components-verify");
            a.couch_sync_popup();
            assert_eq!(sheet(a).note, install::Components::VERIFY_NOTICE);
            let verify = action_row(a, Action::Verify).unwrap();
            assert_eq!(sheet(a).choices[verify].1, "Проверить файлы");
            assert_ne!(sheet(a).selected, verify);
            assert!(action_row(a, Action::Retry).is_none());
            a.preview_components(i, "console-components-error");
            a.couch_sync_popup();
            assert!(action_row(a, Action::Verify).is_none());
            assert!(action_row(a, Action::Retry).is_some());
        });
    }

    #[gpui::test]
    fn same_game_components_cannot_inherit_a_painted_retry(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.begin_couch(cx);
            let i = a.index("alan-wake");
            a.preview_components(i, "console-components-error");
            a.couch_sync_popup();
            assert!(matches!(
                sheet(a).choices[0].2,
                Order::Act(A::Ui(Cmd::Components(_, Action::Retry)))
            ));
            let old = sheet(a).id;
            sheet(a).simulate_paint();
            a.preview_components(i, "console-components-loading");
            a.couch_sheet_pick(old, Some(0), cx);
            assert!(matches!(sheet(a).choices[0].2, Order::Dismiss));
            let loading = sheet(a).id;
            sheet(a).simulate_paint();
            a.preview_components(i, "console-components");
            a.couch_input(Pad::A, cx);
            assert_ne!(loading, sheet(a).id);
            assert!(sheet(a).presented.get().is_none());
            assert!(sheet(a)
                .choices
                .iter()
                .any(|c| matches!(c.2, Order::Act(A::Ui(Cmd::Components(_, Action::Disk))))));
            a.couch_input(Pad::B, cx);
            assert!(a.popup == D::None && a.rt.couch.active);
        });
    }
}
