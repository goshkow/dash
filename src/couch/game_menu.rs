//! Game actions belong to the tile or personal page that opened them.
//! A confirmation additionally belongs to a particular running game window.
use super::*;
use crate::install::play::Edit;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Context {
    tab: Tab,
    card: Option<u64>,
    copy: Option<u64>,
    playing: bool,
    window: Option<u64>,
}

impl Context {
    fn new(app: &Launcher, i: usize) -> Self {
        let playing = app.is_playing(&app.games[i]);
        Self {
            tab: app.rt.couch.tab,
            card: app.rt.couch.card.as_ref().map(|card| card.ticket),
            copy: app.game_copy_key(i, 0),
            playing,
            window: if playing { app.running_game_stamp(i) } else { None },
        }
    }

    fn current(self, app: &Launcher, sheet: &Sheet) -> Option<usize> {
        let i = sheet.controller_game(app)?;
        (sheet.binding == Some(settings::Binding::new(app))
            && app.focused_couch_game() == Some(i)
            && self == Self::new(app, i))
            .then_some(i)
    }
}

impl Sheet {
    pub(crate) fn game_dropdown(&self) -> bool {
        self.context.is_some() && self.choices.iter().any(|row| matches!(row.2, Order::MainMenu))
    }
}

impl Launcher {
    fn focused_couch_game(&self) -> Option<usize> {
        let state = &self.rt.couch;
        if !state.active || !matches!(state.tab, Tab::Home | Tab::Library)
            || state.on_folder() || !self.couch_valid()
        {
            return None;
        }
        let Entry::Game(i, _) = state.focused()? else { return None };
        if state.card.as_ref().is_some_and(|card| !card.home || card.index != *i || card.zoom) {
            return None;
        }
        Some(*i)
    }

    pub(super) fn couch_options(&mut self) {
        if let Some(i) = self.focused_couch_game() {
            self.rt.couch.sheet = Some(self.couch_game_sheet(i));
        } else {
            self.couch_menu();
        }
    }

    pub(super) fn sync_game_options(&mut self) {
        if self.rt.couch.sheet.as_ref().is_some_and(|sheet| {
            sheet.context.is_some_and(|context| context.current(self, sheet).is_none())
        }) {
            self.rt.couch.sheet = None;
        }
    }

    pub(super) fn add_game_options(&self, i: usize, sheet: &mut Sheet) {
        let game = &self.games[i];
        let context = Context::new(self, i);
        sheet.context = Some(context);
        // Keep X → Down → A on achievements for games that aren't running.
        let library_actions = |sheet: &mut Sheet| {
            sheet.push(
                if game.favorite { "heart_on" } else { "heart" },
                if game.favorite { "Убрать из избранного" } else { "В избранное" },
                Order::Act(A::Favorite(i)),
            );
            if self.has_couch_awards(i) {
                sheet.push("trophy", "Достижения", Order::Awards(i));
            }
        };
        if context.playing {
            sheet.note = format!("В игре   ·   {}", sheet.note);
            sheet.push("play", "Вернуться в игру", Order::ResumeGame);
            sheet.push("x", "Закрыть игру", Order::AskCloseGame);
        } else {
            library_actions(sheet);
        }
        // Settings are per copy. They only affect future launches, even
        // when the game is already running. Store/owner changes stay locked.
        let before = sheet.choices.len();
        if !self.rt.loading {
            for n in 0..game.sources.len() {
                let Some(scope) = self.play_scope(i, n) else { continue };
                if !context.playing && !self.couch_copy_idle(game, n) {
                    continue;
                }
                let title = if game.sources.len() == 1 {
                    "Свойства".to_owned()
                } else {
                    format!("Свойства   ·   {}", super::launch::copy_label(game, n))
                };
                sheet.push("gear", title, Order::Launch(scope, Edit::Open));
            }
        }
        if sheet.choices.len() == before {
            sheet.push("gear", "Свойства", Order::GameProperties);
        }
        if context.playing {
            library_actions(sheet);
        }
        if self.visible(game) {
            if let Some((title, icon, action)) = self.repair_row(i) {
                sheet.push(icon, title, Order::Act(action));
            }
            sheet.action("eye-off", "Скрыть из библиотеки", Cmd::Game(i, GameAction::Hide));
            if let Some((title, icon, action)) = self.removal_row(i) {
                sheet.push(icon, title, Order::Act(action));
            }
        }
        if let Some(target) = self.chat_alert_target() {
            sheet.push("chat", "Открыть новый чат", Order::Chat(target));
        }
        sheet.push("grid", "Меню Big Picture", Order::MainMenu);
    }

    pub(super) fn choose_game_option(&mut self, sheet: Sheet, order: Order, cx: &mut Cx) {
        let Some(context) = sheet.context else { return };
        let Some(i) = context.current(self, &sheet) else { return };
        let game = &self.games[i];
        // couch_choose has removed the sheet. Do not cover a window error
        // with a stale menu or retry with a different process.
        match order {
            Order::ResumeGame if context.playing => {
                if self.resume_running_game(i, cx) {
                    self.couch_accepted();
                }
            }
            Order::AskCloseGame if context.playing => {
                if context.window.is_none() {
                    self.notice("Не удалось определить окно игры. Закройте её из самой игры.");
                    return;
                }
                let mut confirm = Sheet::new(
                    "Закрыть игру?",
                    format!("Несохранённый прогресс может быть потерян.\n{}", game.title),
                );
                confirm.game = sheet.game;
                confirm.binding = sheet.binding;
                confirm.context = Some(context);
                confirm.push("back", "Отмена", Order::Dismiss);
                confirm.push("x", "Закрыть игру", Order::CloseGame);
                self.rt.couch.sheet = Some(confirm);
            }
            Order::CloseGame if context.playing && context.window.is_some() => {
                if self.close_running_game(i, cx) {
                    self.couch_accepted();
                }
            }
            Order::GameProperties => {
                let mut facts = vec![game.title.clone(), sheet.note];
                for source in &game.sources {
                    if source.dir.is_absolute() {
                        facts.push(source.dir.display().to_string());
                    }
                }
                let mut properties = Sheet::new("Свойства игры", facts.join("\n"));
                properties.game = sheet.game;
                properties.binding = sheet.binding;
                properties.context = Some(context);
                properties.push("back", "Назад", Order::Dismiss);
                properties.push("library", "Подробнее в основном окне", Order::Desktop(A::Go(P::Game(i))));
                self.rt.couch.sheet = Some(properties);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    #[gpui::test]
    fn removal_in_big_picture_stays_on_the_game_and_defaults_to_cancel(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.games.truncate(1);
            let game = &mut a.games[0];
            game.owned = true;
            game.sources = vec![model::Launch {
                target: Target::Steam(42),
                dir: r"D:\Games\Test".into(),
                bytes: 42,
            }];
            library::select(game, 0);
            a.begin_couch(cx);
            a.demo = false;
            a.couch_input(Pad::X, cx);
            let menu = a.rt.couch.sheet.as_ref().unwrap();
            let n = menu.choices.iter().position(|row| {
                matches!(row.2, Order::Act(A::Show(D::Delete(0))))
            }).unwrap();
            menu.simulate_paint();
            a.couch_sheet_pick(menu.id, Some(n), cx);
            let confirm = a.rt.couch.sheet.as_ref().unwrap();
            let D::Remove(0, key) = a.popup else { panic!("expected confirmation") };
            assert!(confirm.note.contains(r"D:\Games\Test"));
            assert!(matches!(confirm.choices[confirm.selected].2, Order::Dismiss));
            assert!(matches!(confirm.choices[1].2,
                Order::Act(A::Ui(Cmd::Game(0, GameAction::Remove(k)))) if k == key));
            assert_eq!(confirm.choices.len(), 3);
            for line in a.removal_prompt(0, key).help {
                assert!(confirm.note.contains(line));
            }
            assert!(matches!(confirm.choices[2].2,
                Order::Act(A::Ui(Cmd::Game(0, GameAction::RemoveChecked(k)))) if k == key));
            confirm.simulate_paint();
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::Down, cx);
            assert_eq!(a.rt.couch.sheet.as_ref().unwrap().selected, 2);
            a.couch_input(Pad::Up, cx);
            a.couch_input(Pad::Up, cx);
            a.rt.couch.sheet.as_ref().unwrap().simulate_paint();
            a.couch_input(Pad::A, cx);
            assert!(a.popup == D::None && a.rt.couch.sheet.is_none());
            assert!(a.rt.couch.active && a.games[0].installed() && a.rt.transfers.is_empty());
        });
    }
}
