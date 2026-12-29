//! Game actions belong to the tile or personal page that opened them.
//! A confirmation additionally belongs to a particular running game window.
use super::*;
use crate::install::play::Edit;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Context {
    tab: Tab,
    card: Option<u64>,
    playing: bool,
    window: Option<u64>,
}

impl Context {
    fn new(app: &Launcher, i: usize) -> Self {
        let playing = app.is_playing(&app.games[i]);
        Self {
            tab: app.rt.couch.tab,
            card: app.rt.couch.card.as_ref().map(|card| card.ticket),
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
        if !self.rt.loading && (context.playing || self.couch_game_idle(game)) {
            for n in 0..game.sources.len() {
                let Some(scope) = self.play_scope(i, n) else { continue };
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
