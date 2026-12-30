//! The controller draft lives only on the sheet. Changing a value replaces the
//! painted controls, but a pending Steam scan still belongs to the same draft.
use super::*;
use crate::install::options;
use crate::install::play::{Choices, Draft, Edit, Scope, FLAGS};

const KEYS: &str = "1234567890-qwertyuiop+asdfghjkl_=zxcvbnm.,\"/";
const SPACE: usize = KEYS.len();
const ERASE: usize = SPACE + 1;
const PASTE: usize = SPACE + 2;
const DONE: usize = SPACE + 3;

// Two executables can share a directory or have the same name on different drives.
pub(super) fn copy_label(game: &Game, n: usize) -> String {
    fn label(target: &Target) -> std::borrow::Cow<'_, str> {
        match target {
            Target::File(path) => path.file_name().unwrap_or_default().to_string_lossy(),
            _ => target.store().label().into(),
        }
    }
    let source = &game.sources[n];
    let name = label(&source.target);
    if game
        .sources
        .iter()
        .enumerate()
        .any(|(m, copy)| m != n && name.eq_ignore_ascii_case(&label(&copy.target)))
    {
        format!("{name}   ·   {}", source.dir.display())
    } else {
        name.into_owned()
    }
}

// BoundGame guards the ordered targets. A rescan may replace an installation
// on the same drive or change the pending owner request.
#[derive(PartialEq, Eq)]
pub(super) enum Copies {
    Sources {
        scopes: Vec<Scope>,
        states: Vec<SourceState>,
    },
    Primary(Vec<(std::path::PathBuf, Option<u64>)>),
    Owners {
        source: Scope,
        request: Option<install::Request>,
        owners: Vec<(u64, Option<String>)>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SourceState {
    Access(GameAccess),
    Download,
}

pub(crate) struct Panel {
    scope: Scope,
    ticket: u64,
    pub draft: Draft,
    previous: Option<String>,
}

impl Panel {
    pub const COLS: usize = 11;
    pub const ROWS: usize = KEYS.len() / Self::COLS;
    pub const BUTTONS: usize = DONE - SPACE + 1;

    pub fn typing(&self) -> bool {
        self.previous.is_some()
    }

    fn move_key(key: usize, button: Pad) -> usize {
        let columns = if key < SPACE {
            Self::COLS
        } else {
            Self::BUTTONS
        };
        let column = if key < SPACE {
            key % columns
        } else {
            key - SPACE
        };
        match button {
            Pad::Left if column > 0 => key - 1,
            Pad::Right if column + 1 < columns => key + 1,
            Pad::Up if key >= SPACE => {
                SPACE - Self::COLS + (2 * column + 1) * Self::COLS / (2 * Self::BUTTONS)
            }
            Pad::Up if key >= Self::COLS => key - Self::COLS,
            Pad::Down if key + Self::COLS < SPACE => key + Self::COLS,
            Pad::Down if key < SPACE => SPACE + (2 * column + 1) * Self::BUTTONS / (2 * Self::COLS),
            Pad::RT => DONE,
            Pad::LT => 0,
            _ => key,
        }
    }
}

impl Sheet {
    fn focus_launch(&mut self, scope: Scope, edit: Edit) {
        self.selected = self
            .choices
            .iter()
            .position(|row| matches!(row.2, Order::Launch(s, e) if s == scope && e == edit))
            .unwrap_or_default();
    }
}

impl Launcher {
    pub(super) fn couch_source_state(&self, source: &Launch) -> SourceState {
        if self.rt.transfers.iter().any(|row| row.matches(&source.target)) {
            SourceState::Download
        } else {
            SourceState::Access(self.installed_source_access(source))
        }
    }

    // PICS and Epic catalog replies can change access without changing the
    // account generation. Replace the painted sheet before accepting input.
    pub(super) fn sync_couch_sources(&mut self) {
        let D::Choose(i, true) = self.popup else { return };
        let Some(sheet) = self.rt.couch.sheet.as_ref().filter(|s| s.native == self.popup) else {
            return;
        };
        let Some(Copies::Sources { states, .. }) = &sheet.copies else { return };
        let Some(game) = self.games.get(i) else { return };
        if sheet.game.as_ref().is_none_or(|bound| !bound.matches(game))
            || game.sources.iter()
                .map(|s| self.couch_source_state(s))
                .eq(states.iter().copied())
        {
            return;
        }
        let mut next = self.couch_native_sheet();
        next.selected = sheet.selected.min(next.choices.len().saturating_sub(1));
        self.rt.couch.sheet = Some(next);
    }

    pub(super) fn couch_owner_copies(&self, i: usize) -> Option<Copies> {
        let (slot, copy) = self.owner_source(i)?;
        Some(Copies::Owners {
            source: self.play_scope(i, slot)?,
            request: self.rt.accounts.pending_install.as_ref().map(|(intent, _)| *intent),
            owners: self.rt.owners(&copy.target).into_iter()
                .map(|slot| (slot, self.rt.identity(slot)))
                .collect(),
        })
    }

    fn primary_copies(&self, game: &Game) -> Option<Copies> {
        // As in the desktop library, this only changes the preferred target.
        // Transfers stay bound to their own copy and owner across a reorder.
        (self.visible(game)
            && game.sources.len() > 1
            && !self.rt.loading
            && !self.game_in_use(game)
            && !self.rt.starting.contains(&game.uid))
            .then(|| Copies::Primary(game.sources.iter()
                .map(|s| (s.dir.clone(), self.rt.preferred_owner(&s.target)))
                .collect()))
    }

    pub(super) fn couch_copy_action_current(&self, sheet: &Sheet, order: Order) -> bool {
        let current = match order {
            Order::Act(A::Ui(Cmd::SelectSource(i, n, install))) => {
                if sheet.native != D::Choose(i, install) {
                    return false;
                }
                let Some(Copies::Sources { scopes, .. }) = &sheet.copies else {
                    return false;
                };
                let Some(source) = self.games.get(i).and_then(|game| game.sources.get(n)) else {
                    return false;
                };
                // Xbox activation has no executable scope. BoundGame already
                // checked its identity and position in the report.
                return matches!(source.target, Target::Xbox(_))
                    || sheet.binding == Some(settings::Binding::new(self))
                        && self.source_choice_scope(i, n).is_some_and(|s| scopes.contains(&s));
            }
            Order::Act(A::Ui(Cmd::Primary(i, slot))) => {
                if self.popup != D::None || sheet.controller_game(self) != Some(i)
                    || slot == 0 || slot >= self.games[i].sources.len()
                {
                    return false;
                }
                self.primary_copies(&self.games[i])
            }
            Order::Act(A::Ui(Cmd::UseOwner(..) | Cmd::RememberOwner)) => {
                let D::Owners(i) = sheet.native else { return false };
                self.couch_owner_copies(i)
            }
            _ => return true,
        };
        sheet.binding == Some(settings::Binding::new(self))
            && current.is_some()
            && sheet.copies == current
    }

    pub(super) fn refresh_couch_copy(&mut self, i: usize) {
        self.rt.couch.revision = None;
        self.couch_refresh();
        if matches!(self.rt.couch.focused(), Some(Entry::Game(index, _)) if *index == i) {
            let mut menu = self.couch_game_sheet(i);
            menu.note = format!("Основная копия · {}", self.games[i].store.label());
            if let Some(scope) = self.play_scope(i, 0) {
                menu.focus_launch(scope, Edit::Open);
            }
            self.rt.couch.sheet = Some(menu);
        }
    }

    pub(super) fn couch_game_idle(&self, game: &Game) -> bool {
        !self.is_playing(game)
            && !self.rt.starting.contains(&game.uid)
            && self.transfer_for(game).is_none()
    }

    // Components and DLC address a particular installation, not whichever
    // store currently owns the Play button. Recheck on confirmation as well.
    pub(super) fn couch_copy_idle(&self, game: &Game, slot: usize) -> bool {
        use crate::native::activity_index::normalized;
        let Some(copy) = game.sources.get(slot) else { return false };
        !self.game_files_in_use(game, &copy.target, &copy.dir)
            && !game.sources.iter().any(|other| {
                (self.rt.installs.contains(&other.target)
                    || self.rt.transfers.iter().any(|t| t.matches(&other.target)))
                    && (copy.target == other.target
                        || normalized(&copy.dir).zip(normalized(&other.dir))
                            .is_none_or(|(a, b)| a.starts_with(&b) || b.starts_with(&a)))
            })
    }

    pub(super) fn couch_launch_rows(&self, i: usize, sheet: &mut Sheet) {
        if self.rt.loading {
            return;
        }
        let game = &self.games[i];
        sheet.copies = self.primary_copies(game);
        for (n, source) in game.sources.iter().enumerate() {
            let store = source.target.store();
            let copy = copy_label(game, n);
            let launch = self.play_scope(i, n).filter(|_| self.couch_copy_idle(game, n));
            if n != 0 && sheet.copies.is_some() {
                sheet.action(
                    store.icon(),
                    format!("Сделать основной   ·   {copy}"),
                    Cmd::Primary(i, n),
                );
            }
            if let Some(action) = self.install_folder_action(i, n) {
                sheet.push(
                    "folder",
                    format!("Открыть папку   ·   {copy}"),
                    Order::Act(action),
                );
            }
            if let Some(scope) = launch.filter(|_| self.can_change_components(i, n)) {
                sheet.push(
                    store.icon(),
                    format!("Компоненты   ·   {copy}"),
                    Order::ManageComponents(scope),
                );
            }
        }
    }

    pub(super) fn current_launch(&self, sheet: &Sheet, scope: Scope) -> bool {
        self.rt.couch.active
            && self.popup == D::None
            && !self.rt.loading
            && sheet.binding == Some(settings::Binding::new(self))
            && self.play_scope(scope.game, scope.source) == Some(scope)
            && sheet.controller_game(self) == Some(scope.game)
            && (self.couch_copy_idle(&self.games[scope.game], scope.source)
                || self.is_playing(&self.games[scope.game]))
    }

    pub(super) fn sync_couch_launch(&mut self) {
        if self.rt.couch.sheet.as_ref().is_some_and(|sheet| {
            sheet
                .launch
                .as_ref()
                .is_some_and(|p| !self.current_launch(sheet, p.scope))
        }) {
            self.rt.couch.sheet = None;
        }
    }

    pub(super) fn back_couch_launch(&mut self, cx: &mut Cx) -> bool {
        let Some(sheet) = self.rt.couch.sheet.take_if(|s| s.launch.is_some()) else {
            return false;
        };
        if let Some(scope) = sheet.launch.as_ref().map(|p| p.scope) {
            self.edit_couch_launch(sheet, scope, Edit::Back, cx);
        }
        true
    }

    pub(super) fn open_launch_input(&mut self, sheet: Sheet, scope: Scope) {
        if !self.current_launch(&sheet, scope) {
            return;
        }
        let Some(mut panel) = sheet.launch.filter(|p| p.scope == scope && !p.draft.picker) else {
            return;
        };
        panel.previous = Some(panel.draft.editor.text.clone());
        panel.draft.hint = None;
        let mut keys = Sheet::new("Параметры запуска", sheet.note);
        keys.bind(scope.game, &self.games[scope.game]);
        keys.binding = sheet.binding;
        for (n, key) in KEYS.chars().enumerate() {
            keys.push("", key.to_string(), Order::LaunchKey(n));
        }
        for name in ["Пробел", "Стереть", "Вставить", "Готово"] {
            keys.push("", name, Order::LaunchKey(keys.choices.len()));
        }
        keys.selected = KEYS.find('-').unwrap_or_default();
        keys.launch = Some(panel);
        self.rt.couch.sheet = Some(keys);
    }

    pub(super) fn type_launch_key(&mut self, mut sheet: Sheet, key: usize, cx: &mut Cx) {
        let Some(mut panel) = sheet.launch.take().filter(|p| p.typing()) else {
            return;
        };
        let scope = panel.scope;
        if !self.current_launch(&sheet, scope) {
            return;
        }
        let d = &mut panel.draft;
        d.hint = None;
        match key {
            DONE => {
                if let Err(message) = options::parse(&d.editor.text) {
                    d.hint = Some(message);
                } else {
                    // Done changes only the open properties draft. Saving it
                    // still requires an explicit press on the properties page.
                    panel.previous = None;
                    self.show_couch_launch(panel, Edit::Open);
                    return;
                }
            }
            ERASE => d.editor.erase(false, false),
            PASTE => d.paste_clipboard(cx),
            _ => {
                if let Some(text) = if key == SPACE {
                    Some(" ")
                } else {
                    KEYS.get(key..=key)
                } {
                    d.hint = (!d.editor.replace(text, options::MAX)).then_some(options::TOO_LONG);
                }
            }
        }
        sheet.launch = Some(panel);
        self.rt.couch.sheet = Some(sheet);
    }

    fn launch_keyboard(&self) -> bool {
        self.rt
            .couch
            .sheet
            .as_ref()
            .and_then(|s| s.launch.as_deref())
            .is_some_and(Panel::typing)
    }

    pub(super) fn couch_launch_key(&mut self, event: &KeyDownEvent, cx: &mut Cx) -> bool {
        if !self.launch_keyboard() {
            return false;
        }
        self.couch_sync_popup();
        if !self.launch_keyboard() {
            cx.notify();
            return true;
        }
        self.rt.updater.activity();
        self.rt.couch.keyboard = true;
        match event.keystroke.key.as_str() {
            "escape" if !event.is_held => {
                self.back_couch_launch(cx);
            }
            "enter" if !event.is_held => {
                if let Some(sheet) = self.rt.couch.sheet.take() {
                    self.type_launch_key(sheet, DONE, cx);
                }
            }
            "escape" | "enter" => {}
            _ => {
                self.rt.couch.gesture.typing();
                if let Some(p) = self.rt.couch.sheet.as_mut().and_then(|s| s.launch.as_mut()) {
                    p.draft.key(&event.keystroke, cx);
                }
            }
        };
        cx.notify();
        true
    }

    pub(super) fn couch_launch_input(&mut self, button: Pad, cx: &mut Cx) -> bool {
        let Some(sheet) = self.rt.couch.sheet.as_mut() else {
            return false;
        };
        let Some(panel) = sheet.launch.as_mut().filter(|p| p.typing()) else {
            return false;
        };
        match button {
            Pad::B | Pad::Back => self.couch_dismiss(cx),
            Pad::LB | Pad::RB => {
                let editor = &mut panel.draft.editor;
                editor.go(editor.adjacent(button == Pad::RB, false), false);
            }
            Pad::A => {
                let (id, selected) = (sheet.id, sheet.selected);
                self.couch_choose(id, selected, cx);
            }
            Pad::X | Pad::Y | Pad::Start if sheet.visible(sheet.selected) => {
                let key = match button {
                    Pad::X => ERASE,
                    Pad::Y => SPACE,
                    _ => DONE,
                };
                if let Some(sheet) = self.rt.couch.sheet.take() {
                    self.type_launch_key(sheet, key, cx);
                }
            }
            _ => sheet.selected = Panel::move_key(sheet.selected, button),
        }
        true
    }

    pub(super) fn edit_couch_launch(
        &mut self,
        sheet: Sheet,
        scope: Scope,
        edit: Edit,
        cx: &mut Cx,
    ) {
        if !self.current_launch(&sheet, scope) {
            return;
        }
        if edit == Edit::Open {
            let (draft, scan) = self.load_play(scope, cx);
            let ticket = sheet.id;
            self.show_couch_launch(
                Box::new(Panel {
                    scope,
                    ticket,
                    draft,
                    previous: None,
                }),
                Edit::Picker,
            );
            if let Some(scan) = scan {
                cx.spawn(async move |weak, cx| {
                    let choices = scan.await;
                    let _ = weak.update(cx, |app, cx| {
                        app.finish_couch_launch(ticket, choices);
                        cx.notify();
                    });
                })
                .detach();
            }
            return;
        }
        let Some(mut panel) = sheet.launch.filter(|p| p.scope == scope) else {
            return;
        };
        if let Some(previous) = panel.previous.take() {
            if edit == Edit::Back {
                panel.draft.editor.select_all();
                panel.draft.editor.replace(&previous, options::MAX);
            }
            panel.draft.hint = None;
            self.show_couch_launch(panel, Edit::Open);
            return;
        }
        if edit == Edit::Save || (edit == Edit::Back && !panel.draft.picker) {
            if edit == Edit::Save && !self.save_play(scope, &panel.draft) {
                self.show_couch_launch(panel, Edit::Save);
                return;
            }
            let mut menu = self.couch_game_sheet(scope.game);
            menu.focus_launch(scope, Edit::Open);
            self.rt.couch.sheet = Some(menu);
            return;
        }
        panel.draft.edit(edit);
        let focus = match edit {
            Edit::Choose(_) | Edit::Back => Edit::Picker,
            _ => edit,
        };
        self.show_couch_launch(panel, focus);
    }

    fn finish_couch_launch(&mut self, ticket: u64, choices: Choices) {
        let Some(sheet) = self.rt.couch.sheet.as_ref() else {
            return;
        };
        let Some(panel) = sheet.launch.as_ref() else {
            return;
        };
        if panel.ticket != ticket
            || !panel.draft.waiting
            || !self.current_launch(sheet, panel.scope)
        {
            return;
        }
        let focus = match sheet.choices[sheet.selected].2 {
            Order::Launch(_, edit) => edit,
            Order::LaunchInput(_) => Edit::Open,
            Order::LaunchKey(_) => {
                // A background scan changes no keys. Keep the same keyboard
                // ticket, selection and caret even in the middle of a paste.
                if let Some(p) = self.rt.couch.sheet.as_mut().and_then(|s| s.launch.as_mut()) {
                    p.draft.waiting = false;
                    p.draft.choices = choices;
                }
                return;
            }
            _ => return,
        };
        let Some(mut panel) = self.rt.couch.sheet.take().and_then(|s| s.launch) else {
            return;
        };
        panel.draft.waiting = false;
        panel.draft.choices = choices;
        self.show_couch_launch(panel, focus);
    }

    fn show_couch_launch(&mut self, panel: Box<Panel>, focus: Edit) {
        let scope = panel.scope;
        let game = &self.games[scope.game];
        let store = game.sources[scope.source].target.store();
        let d = &panel.draft;
        let mode = if store == Store::Epic {
            "Язык запуска"
        } else {
            "Вариант запуска"
        };
        let title = if d.picker {
            mode
        } else {
            "Свойства игры"
        };
        let source = d.local_file.as_deref().unwrap_or(store.label());
        let mut sheet = Sheet::new(title, format!("{source}   ·   {}", game.title));
        if self.is_playing(game) && !d.picker {
            sheet.note.push_str("\nИзменения вступят в силу при следующем запуске.");
        }
        sheet.bind(scope.game, game);
        sheet.binding = Some(settings::Binding::new(self));
        let action = |edit| Order::Launch(scope, edit);
        if d.picker {
            for (n, (id, name)) in std::iter::once((None, "По умолчанию"))
                .chain(d.choices.iter().map(|(id, name)| (Some(id), name.as_str())))
                .enumerate()
            {
                let current = d.mode.as_ref() == id;
                if current {
                    sheet.selected = n;
                }
                sheet.push(
                    if current { "check" } else { store.icon() },
                    name,
                    action(Edit::Choose(n)),
                );
            }
        } else {
            if d.local_file.is_none() && !d.waiting && (!d.choices.is_empty() || d.mode.is_some()) {
                let choice = d.choice().unwrap_or("Недоступен");
                sheet.push(
                    "list",
                    format!("{mode}   ·   {choice}"),
                    action(Edit::Picker),
                );
            }
            let input = sheet.choices.len();
            sheet.push(
                "gear",
                "Изменить параметры запуска",
                Order::LaunchInput(scope),
            );
            for &(flag, name) in FLAGS {
                let icon = match flag {
                    "-windowed" => "grid",
                    "-novid" => "play",
                    _ => "bolt",
                };
                sheet.push(icon, name, action(Edit::Toggle(flag)));
            }
            if !d.editor.text.is_empty() {
                sheet.push(
                    "bin",
                    "Очистить дополнительные параметры",
                    action(Edit::Clear),
                );
            }
            if d.mode.is_some() {
                sheet.push("refresh", "Сбросить всё", action(Edit::Reset));
            }
            if d.validation().is_none() {
                sheet.push("check", "Сохранить", action(Edit::Save));
            }
            sheet.push("back", "Выйти без сохранения", action(Edit::Back));
            if focus == Edit::Open {
                sheet.selected = input;
            } else {
                sheet.focus_launch(scope, focus);
            }
        }
        sheet.launch = Some(panel);
        self.rt.couch.sheet = Some(sheet);
    }

    #[cfg(feature = "previews")]
    pub(crate) fn preview_couch_launch(&mut self, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        let input = self
            .snapshot
            .as_deref()
            .is_some_and(|s| s.ends_with("console-launch-input"));
        let menu = self.snapshot.as_deref() == Some("console-game-menu");
        let steam = self.snapshot.as_deref() == Some("console-launch-steam") || input || menu;
        let i = self.index(if steam { "deadlock" } else { "alan-wake" });
        let game = &mut self.games[i];
        if !steam {
            game.store = Store::Epic;
        }
        game.owned = true;
        game.drive = 'D';
        game.sources = vec![model::Launch {
            target: if steam {
                Target::Steam(game.steam)
            } else {
                Target::Epic("demo:alan-wake".into())
            },
            dir: if menu {
                std::env::temp_dir()
            } else {
                r"D:\Games\Demo".into()
            },
            bytes: 35_000_000_000,
        }];
        self.rt.prefs.controls.symbols = crate::controls::Symbols::PlayStation;
        self.toggle_couch(cx);
        if let Some(n) = self
            .rt
            .couch
            .rows
            .iter()
            .position(|row| matches!(row, Entry::Game(index, _) if *index == i))
        {
            self.rt.couch.select(n, false);
        }
        let Some(scope) = self.play_scope(i, 0) else {
            return;
        };
        if menu {
            if std::env::var("DASH_PREVIEW_GAME_MENU").as_deref() == Ok("running") {
                self.rt.playing.insert(self.games[i].uid.clone());
                self.bind_couch_action();
                self.couch_options();
                return;
            }
            let mut menu = self.couch_game_sheet(i);
            menu.focus_launch(scope, Edit::Open);
            self.rt.couch.sheet = Some(menu);
            return;
        }
        let (mut draft, _) = self.load_play(scope, cx);
        if steam {
            draft.choices = vec![
                ("demo".into(), "1. DirectX 11   ·   64 бит".into()),
                ("demo-vk".into(), "2. Vulkan   ·   64 бит".into()),
            ];
            draft.mode = Some("demo-vk".into());
            draft.editor.replace("-novid +fps_max 120", 256);
        } else {
            draft.mode = Some("ru".into());
            draft.picker = self.snapshot.as_deref() == Some("console-launch-languages");
            draft.editor.replace("-windowed -w 1920 -h 1080", 256);
        }
        self.show_couch_launch(
            Box::new(Panel {
                scope,
                ticket: 0,
                draft,
                previous: None,
            }),
            Edit::Picker,
        );
        if input {
            if let Some(sheet) = self.rt.couch.sheet.take() {
                self.open_launch_input(sheet, scope);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    fn game_menu(a: &mut Launcher, cx: &mut Cx) {
        a.games.truncate(1);
        let game = &mut a.games[0];
        game.owned = true;
        game.drive = 'D';
        game.sources = [Target::Steam(42), Target::Epic("test-epic".into())]
            .into_iter()
            .map(|target| model::Launch {
                target,
                dir: r"D:\Games\Test".into(),
                bytes: 42,
            })
            .collect();
        a.begin_couch(cx);
        a.couch_input(Pad::X, cx);
    }

    fn sheet(a: &Launcher) -> &Sheet {
        a.rt.couch.sheet.as_ref().unwrap()
    }

    fn panel(a: &Launcher) -> &Panel {
        sheet(a).launch.as_ref().unwrap()
    }

    fn pick(a: &mut Launcher, source: usize, edit: Edit, cx: &mut Cx) {
        let s = sheet(a);
        let n = s.choices.iter().position(|row| matches!(row.2, Order::Launch(scope, e) if scope.source == source && e == edit)).unwrap();
        s.simulate_paint();
        a.couch_sheet_pick(s.id, Some(n), cx);
        assert!(a.rt.couch.active && a.popup == D::None && a.play_draft.is_none());
    }

    fn select(a: &mut Launcher, target: impl Fn(Order) -> bool, cx: &mut Cx) {
        let s = sheet(a);
        let n = s.choices.iter().position(|row| target(row.2)).unwrap();
        s.simulate_paint();
        a.couch_sheet_pick(s.id, Some(n), cx);
    }

    #[gpui::test]
    fn source_picker_refreshes_after_pics_and_ignores_the_previous_click(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.rt = runtime::Runtime::default();
            game_menu(a, cx);
            a.demo = false;
            a.games[0].sources.swap(0, 1);
            let _rx = a.rt.steam.test_update_catalog(42, 1);
            a.rt.accounts.invalidate_owners();
            a.rt.steam.licenses_changing = true;
            a.popup = D::Choose(0, true);
            a.couch_sync_popup();
            a.couch_input(Pad::Down, cx);
            let old = sheet(a).id;
            assert!(matches!(sheet(a).choices[1].2, Order::AwaitSource));
            sheet(a).simulate_paint();
            a.couch_input(Pad::A, cx);
            assert_eq!(sheet(a).id, old);
            a.rt.steam.licenses_changing = false;
            a.couch_sheet_pick(old, Some(1), cx);
            assert_ne!(sheet(a).id, old);
            assert_eq!(sheet(a).selected, 1);
            assert!(matches!(
                sheet(a).choices[1].2,
                Order::Act(A::Ui(Cmd::SelectSource(0, 1, true)))
            ));
            assert!(a.popup == D::Choose(0, true) && a.rt.starting.is_empty());
        });
    }

    #[gpui::test]
    fn source_picker_never_toggles_a_transfer_that_started_after_paint(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            game_menu(a, cx);
            a.games[0].sources.swap(0, 1);
            a.popup = D::Choose(0, true);
            a.couch_sync_popup();
            let old = sheet(a).id;
            sheet(a).simulate_paint();
            let target = Target::Steam(42);
            let mut row =
                library::downloads::Transfer::pending(target.clone(), "Test".into(), Some('D'));
            row.phase = Phase::Downloading;
            a.rt.installs.preview_running(row.clone());
            a.rt.transfers = vec![row];
            let (owner, job) = a.rt.installs.attempt(&target).unwrap();
            a.couch_sheet_pick(old, Some(1), cx);
            assert_ne!(sheet(a).id, old);
            select(a, |order| matches!(order, Order::Act(A::Go(P::Downloads))), cx);
            assert!(a.rt.couch.tab == Tab::Downloads && a.popup == D::None);
            assert!(matches!(a.games[0].sources[0].target, Target::Epic(_)));
            let (current_owner, current_job) = a.rt.installs.attempt(&target).unwrap();
            assert!(owner == current_owner && job.ptr_eq(&current_job));
        });
    }

    #[gpui::test]
    fn preferred_copy_switch_keeps_the_other_stores_transfer(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            game_menu(a, cx);
            a.games[0].sources[1].dir = r"E:\Epic\Test".into();
            let steam = Target::Steam(42);
            let mut row = library::downloads::Transfer::pending(steam.clone(), "Test".into(), Some('D'));
            row.phase = Phase::Downloading;
            a.rt.installs.preview_running(row.clone());
            a.rt.transfers = vec![row];
            let (owner, job) = a.rt.installs.attempt(&steam).unwrap();
            a.rt.couch.sheet = Some(a.couch_game_sheet(0));
            let options = |a: &Launcher| {
                a.couch_game_sheet(0).choices.into_iter().filter_map(|row| match row.2 {
                    Order::Launch(scope, Edit::Open) => Some(scope.source),
                    _ => None,
                }).collect::<Vec<_>>()
            };
            assert_eq!(options(a), vec![1]);
            select(a, |order| matches!(order, Order::Act(A::Ui(Cmd::Primary(0, 1)))), cx);
            assert_eq!(a.games[0].sources[0].target, Target::Epic("test-epic".into()));
            assert!(a.transfer_for(&a.games[0]).is_none());
            assert_eq!(options(a), vec![0]);
            a.games[0].sources[0].dir = r"d:\games\test\sub".into();
            assert!(options(a).is_empty());
            let (current_owner, current_job) = a.rt.installs.attempt(&steam).unwrap();
            assert!(owner == current_owner && job.ptr_eq(&current_job));
            a.rt.starting.insert(a.games[0].uid.clone());
            assert!(a.primary_copies(&a.games[0]).is_none());
        });
    }

    fn running_game(a: &mut Launcher, cx: &mut Cx) {
        a.motion = false;
        game_menu(a, cx);
        assert!(sheet(a).choices.iter().all(|row| !matches!(
            row.2, Order::ResumeGame | Order::AskCloseGame | Order::CloseGame
        )));
        a.couch_input(Pad::B, cx);
        a.rt.playing.insert(a.games[0].uid.clone());
        a.set_test_running_game_stamp(0, Some(41));
        a.couch_refresh();
        assert_eq!(a.couch_primary(a.rt.couch.focused().unwrap()), "Вернуться в игру");
    }

    #[gpui::test]
    fn running_game_options_reach_properties_and_keep_the_global_menu(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            running_game(a, cx);
            for tab in [Tab::Home, Tab::Library] {
                a.couch_tab(tab, cx);
                a.couch_input(Pad::Start, cx);
                assert!(sheet(a).game_dropdown());
                assert!(matches!(sheet(a).choices[0].2, Order::ResumeGame));
                assert!(matches!(sheet(a).choices[1].2, Order::AskCloseGame));
                pick(a, 1, Edit::Open, cx);
                assert_eq!(panel(a).scope.source, 1);
                a.couch_input(Pad::B, cx);
                select(a, |order| matches!(order, Order::LibraryGame(0)), cx);
                a.couch_input(Pad::Start, cx);
                assert!(sheet(a).game_dropdown());
                select(a, |order| matches!(order, Order::MainMenu), cx);
                assert!(!sheet(a).game_dropdown() && sheet(a).title == "Big Picture");
                a.couch_input(Pad::B, cx);
                a.couch_input(Pad::B, cx);
            }
            a.couch_tab(Tab::Friends, cx);
            a.couch_input(Pad::Start, cx);
            assert!(!sheet(a).game_dropdown() && sheet(a).title == "Big Picture");
        });
    }

    #[gpui::test]
    fn game_close_needs_newly_painted_confirmation_and_defaults_to_cancel(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            running_game(a, cx);
            a.couch_input(Pad::Start, cx);
            let old = sheet(a).id;
            select(a, |order| matches!(order, Order::AskCloseGame), cx);
            let confirm = sheet(a);
            assert_ne!(old, confirm.id);
            assert!(!confirm.game_dropdown() && confirm.note.contains(&a.games[0].title));
            assert!(matches!(confirm.choices[confirm.selected].2, Order::Dismiss));
            assert!(matches!(confirm.choices[1].2, Order::CloseGame));
            let id = confirm.id;
            a.couch_sheet_pick(id, Some(1), cx);
            assert_eq!(sheet(a).id, id);
            sheet(a).simulate_paint();
            a.couch_sheet_pick(old, Some(1), cx);
            assert_eq!(sheet(a).id, id);
            a.couch_input(Pad::A, cx);
            assert!(a.rt.couch.sheet.is_none() && a.popup == D::None && a.is_playing(&a.games[0]));
            a.set_test_running_game_stamp(0, None);
            a.couch_input(Pad::A, cx);
            assert!(a.popup == D::None && a.rt.couch.sheet.is_none());
            a.couch_refresh();
            a.couch_input(Pad::Start, cx);
            select(a, |order| matches!(order, Order::AskCloseGame), cx);
            assert!(a.popup == D::Notice && a.rt.status.contains("окно игры"));
            a.couch_input(Pad::B, cx);
            a.couch_input(Pad::A, cx);
            assert!(a.popup == D::Notice && a.rt.status.contains("окно игры"));
            assert!(a.rt.starting.is_empty() && a.is_playing(&a.games[0]));
        });
    }

    #[gpui::test]
    fn game_close_rejects_replaced_window_game_focus_or_session(cx: &mut TestAppContext) {
        for change in 0..6 {
            let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
            e.update(cx, |a, cx| {
                let other = a.games[1].clone();
                running_game(a, cx);
                a.couch_input(Pad::Start, cx);
                select(a, |order| matches!(order, Order::AskCloseGame), cx);
                let confirm = sheet(a);
                let id = confirm.id;
                confirm.simulate_paint();
                match change {
                    0 => a.set_test_running_game_stamp(0, Some(42)),
                    1 => a.set_test_running_game_stamp(0, None),
                    2 => a.rt.playing.clear(),
                    3 => a.games.insert(0, other),
                    4 => a.rt.couch.select(0, false),
                    _ => a.rt.session += 1,
                }
                a.couch_sheet_pick(id, Some(1), cx);
                assert!(a.rt.couch.sheet.is_none() && a.popup == D::None, "case {change}");
            });
        }
    }

    #[gpui::test]
    fn game_menu_opens_personal_page_on_both_shelves_without_entering_store(
        cx: &mut TestAppContext,
    ) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            a.motion = false;
            game_menu(a, cx);
            for tab in [Tab::Home, Tab::Library] {
                if tab == Tab::Library {
                    a.couch_tab(tab, cx);
                    a.couch_input(Pad::X, cx);
                }
                let tile = a.rt.couch.index();
                select(a, |order| matches!(order, Order::LibraryGame(0)), cx);
                let page = a.rt.couch.card.as_ref().unwrap();
                assert!(page.home && page.index == 0 && a.rt.couch.sheet.is_none());
                a.couch_input(Pad::Y, cx);
                assert!(!sheet(a)
                    .choices
                    .iter()
                    .any(|r| matches!(r.2, Order::LibraryGame(_))));
                select(a, |order| matches!(order, Order::Product(0)), cx);
                assert!(!a.rt.couch.card.as_ref().unwrap().home);
                a.couch_input(Pad::B, cx);
                assert!(a.rt.couch.card.as_ref().unwrap().home);
                a.couch_input(Pad::B, cx);
                assert!(
                    a.rt.couch.card.is_none()
                        && a.rt.couch.tab == tab
                        && a.rt.couch.index() == tile
                );
                a.couch_input(Pad::X, cx);
                select(a, |order| matches!(order, Order::Product(0)), cx);
                assert!(!a.rt.couch.card.as_ref().unwrap().home);
                a.couch_input(Pad::B, cx);
                assert!(a.rt.couch.card.is_none() && a.rt.couch.tab == tab);
            }
        });
    }

    #[gpui::test]
    fn launch_keys_validate_and_stage_only_the_selected_copy(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            game_menu(a, cx);
            pick(a, 1, Edit::Open, cx);
            let input = |order| matches!(order, Order::LaunchInput(_));
            select(a, input, cx);
            sheet(a).simulate_paint();
            a.couch_input(Pad::A, cx);
            a.couch_input(Pad::Start, cx);
            assert!(panel(a).typing() && panel(a).draft.hint.is_some());
            a.couch_input(Pad::B, cx);
            assert!(panel(a).draft.editor.text.is_empty() && !panel(a).typing());
            select(a, input, cx);
            for ch in "-w 1920".chars() {
                let key = KEYS.find(ch).unwrap_or(SPACE);
                select(
                    a,
                    |order| matches!(order, Order::LaunchKey(n) if n == key),
                    cx,
                );
            }
            sheet(a).simulate_paint();
            a.couch_input(Pad::Start, cx);
            assert!(!panel(a).typing() && a.rt.prefs.launch_settings.is_empty());
            pick(a, 1, Edit::Save, cx);
            assert_eq!(
                a.rt.prefs
                    .play_settings(&a.games[0].sources[1].target)
                    .extra,
                "-w 1920"
            );
            assert_eq!(a.rt.prefs.launch_settings.len(), 1);
        });
    }

    #[gpui::test]
    fn local_properties_focus_arguments_and_preserve_the_other_copies(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            game_menu(a, cx);
            for name in ["Версия 1.exe", "Версия 2.exe"] {
                a.games[0].sources.push(model::Launch {
                    target: Target::File(std::path::Path::new(r"D:\Games\Test").join(name)),
                    dir: r"D:\Games\Test".into(),
                    bytes: 42,
                });
            }
            a.rt.couch.sheet = Some(a.couch_game_sheet(0));
            let rows = &sheet(a).choices;
            assert_eq!(
                rows.iter()
                    .filter(|row| matches!(row.2, Order::Launch(_, Edit::Open)))
                    .count(),
                4
            );
            for (source, name) in [(2, "Версия 1.exe"), (3, "Версия 2.exe")] {
                assert!(rows.iter().any(|row| matches!(row.2,
                    Order::Launch(scope, Edit::Open) if scope.source == source
                ) && row.1.contains(name)));
            }
            pick(a, 3, Edit::Open, cx);
            let menu = sheet(a);
            assert!(menu.note.contains("Версия 2.exe"));
            assert!(matches!(
                menu.choices[menu.selected].2,
                Order::LaunchInput(_)
            ));
            assert!(!menu
                .choices
                .iter()
                .any(|row| matches!(row.2, Order::Launch(_, Edit::Picker))));
            for &(flag, _) in FLAGS {
                assert!(menu
                    .choices
                    .iter()
                    .any(|row| matches!(row.2, Order::Launch(_, Edit::Toggle(f)) if f == flag)));
            }
            pick(a, 3, Edit::Toggle("-novid"), cx);
            pick(a, 3, Edit::Save, cx);
            assert_eq!(
                a.rt.prefs
                    .play_settings(&a.games[0].sources[3].target)
                    .extra,
                "-novid"
            );
            for other in &a.games[0].sources[..3] {
                assert!(a.rt.prefs.play_settings(&other.target).extra.is_empty());
            }
            a.games[0].sources.push(model::Launch {
                target: Target::File(r"E:\Games\Test\Версия 2.exe".into()),
                dir: r"E:\Games\Test".into(),
                bytes: 42,
            });
            assert!(copy_label(&a.games[0], 3).contains(r"D:\Games\Test"));
            assert!(copy_label(&a.games[0], 4).contains(r"E:\Games\Test"));
        });
    }

    #[gpui::test]
    fn folder_row_requires_an_installed_directory_and_never_switches_store(
        cx: &mut TestAppContext,
    ) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            game_menu(a, cx);
            let dir = tempfile::tempdir().unwrap();
            a.games[0].sources[0].dir = dir.path().to_owned();
            a.games[0].sources[1].dir = dir.path().join("not-installed");
            let folders = |app: &Launcher| {
                app.couch_game_sheet(0)
                    .choices
                    .into_iter()
                    .filter(|(icon, title, _)| {
                        *icon == "folder" && title.starts_with("Открыть папку")
                    })
                    .map(|(_, title, _)| title)
                    .collect::<Vec<_>>()
            };
            let rows = folders(a);
            assert!(rows.len() == 1 && rows[0].contains("Steam"));
            a.games[0].sources.swap(0, 1);
            assert_eq!(folders(a), rows);
            a.games[0].sources[1].dir.clear();
            assert!(folders(a).is_empty());
        });
    }

    #[test]
    fn keyboard_navigation_reaches_every_key_with_arrows() {
        assert_eq!(Panel::ROWS * Panel::COLS, SPACE);
        let mut visited = [false; DONE + 1];
        let mut pending = vec![0];
        while let Some(key) = pending.pop() {
            if std::mem::replace(&mut visited[key], true) {
                continue;
            }
            for button in [Pad::Up, Pad::Down, Pad::Left, Pad::Right] {
                pending.push(Panel::move_key(key, button));
            }
        }
        assert!(visited.into_iter().all(|v| v));
    }

    #[gpui::test]
    fn compact_launch_keyboard_accepts_physical_keys_and_cancels_stale_input(
        cx: &mut TestAppContext,
    ) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.rt = runtime::Runtime::preview();
            a.motion = false;
            a
        });
        ui.simulate_resize(size(px(960.), px(600.)));
        app.update(ui, |a, cx| {
            game_menu(a, cx);
            pick(a, 0, Edit::Open, cx);
            select(a, |order| matches!(order, Order::LaunchInput(_)), cx);
            a.rt.couch
                .sheet
                .as_mut()
                .unwrap()
                .launch
                .as_mut()
                .unwrap()
                .draft
                .waiting = true;
            sheet(a).simulate_paint();
            a.couch_input(Pad::A, cx);
        });
        ui.simulate_keystrokes("d x 1 1");
        app.update(ui, |a, _| {
            let ticket = panel(a).ticket;
            let id = sheet(a).id;
            a.finish_couch_launch(ticket, vec![("test".into(), "Vulkan".into())]);
            assert!(sheet(a).id == id && sheet(a).visible(DONE));
            assert_eq!(panel(a).draft.editor.text, "-dx11");
        });
        ui.simulate_keystrokes("enter enter backspace 2");
        app.update(ui, |a, _| {
            assert!(panel(a).typing());
            assert_eq!(panel(a).draft.editor.text, "-dx12");
            a.rt.profile_key += 1;
        });
        ui.simulate_keystrokes("enter");
        assert!(app.read_with(ui, |a, _| a.rt.couch.sheet.is_none()
            && a.rt.prefs.launch_settings.is_empty()
            && a.rt.playing.is_empty()));
    }

    #[gpui::test]
    fn epic_edits_are_staged_and_back_restores_the_game_and_source(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            game_menu(a, cx);
            let tile = a.rt.couch.index();
            let epic = a.games[0].sources[1].target.clone();
            pick(a, 1, Edit::Open, cx);
            sheet(a).simulate_paint();
            a.couch_input(Pad::A, cx);
            assert!(panel(a).draft.picker);
            a.couch_input(Pad::Down, cx);
            a.couch_input(Pad::A, cx);
            assert!(panel(a).draft.picker);
            sheet(a).simulate_paint();
            a.couch_input(Pad::A, cx);
            assert_eq!(panel(a).draft.mode.as_deref(), Some("ru"));
            pick(a, 1, Edit::Toggle("-windowed"), cx);
            assert!(a.rt.prefs.launch_settings.is_empty());
            pick(a, 1, Edit::Save, cx);
            let saved = a.rt.prefs.play_settings(&epic);
            assert_eq!(saved.mode.as_deref(), Some("ru"));
            assert_eq!(saved.extra, "-windowed");
            assert_eq!(a.rt.prefs.launch_settings.len(), 1);
            assert!(matches!(sheet(a).choices[sheet(a).selected].2, Order::Launch(scope, Edit::Open) if scope.source == 1));
            pick(a, 1, Edit::Open, cx);
            pick(a, 1, Edit::Picker, cx);
            assert_eq!(sheet(a).selected, 1);
            a.couch_input(Pad::B, cx);
            assert!(!panel(a).draft.picker && sheet(a).selected == 0);
            pick(a, 1, Edit::Clear, cx);
            assert!(panel(a).draft.editor.text.is_empty() && panel(a).draft.mode.is_some());
            a.couch_input(Pad::B, cx);
            assert!(a.rt.prefs.play_settings(&epic) == saved);
            pick(a, 1, Edit::Open, cx);
            pick(a, 1, Edit::Reset, cx);
            pick(a, 1, Edit::Save, cx);
            assert!(a.rt.prefs.launch_settings.is_empty());
            a.couch_input(Pad::B, cx);
            assert!(a.rt.couch.sheet.is_none() && a.rt.couch.index() == tile);
            assert!(a.rt.playing.is_empty() && a.rt.opened.is_empty());
        });
    }

    #[gpui::test]
    fn late_steam_variants_preserve_edits_but_cannot_replace_a_new_draft(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            game_menu(a, cx);
            pick(a, 0, Edit::Open, cx);
            let old = panel(a).ticket;
            a.couch_input(Pad::B, cx);
            pick(a, 0, Edit::Open, cx);
            let ticket = panel(a).ticket;
            a.rt.couch
                .sheet
                .as_mut()
                .unwrap()
                .launch
                .as_mut()
                .unwrap()
                .draft
                .waiting = true;
            pick(a, 0, Edit::Toggle("-novid"), cx);
            a.finish_couch_launch(old, vec![]);
            assert!(panel(a).draft.waiting);
            let stale = sheet(a).id;
            sheet(a).simulate_paint();
            a.finish_couch_launch(ticket, vec![("variant".into(), "Vulkan".into())]);
            assert!(matches!(
                sheet(a).choices[sheet(a).selected].2,
                Order::Launch(_, Edit::Toggle("-novid"))
            ));
            a.couch_input(Pad::A, cx);
            a.couch_sheet_pick(stale, Some(0), cx);
            assert!(panel(a).draft.active("-novid") && !panel(a).draft.picker);
            pick(a, 0, Edit::Picker, cx);
            pick(a, 0, Edit::Choose(1), cx);
            pick(a, 0, Edit::Save, cx);
            let saved = a.rt.prefs.play_settings(&Target::Steam(42));
            assert_eq!(saved.mode.as_deref(), Some("variant"));
            assert_eq!(saved.extra, "-novid");
        });
    }

    #[gpui::test]
    fn compact_picker_scrolls_and_returns_to_the_language_row(cx: &mut TestAppContext) {
        let (app, ui) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let mut a = Launcher::new(focus, Instant::now());
            a.rt = runtime::Runtime::preview();
            a.motion = false;
            a
        });
        ui.simulate_resize(size(px(960.), px(600.)));
        let count = app.update(ui, |a, cx| {
            game_menu(a, cx);
            pick(a, 1, Edit::Open, cx);
            panel(a).draft.choices.len()
        });
        ui.simulate_keystrokes(&format!("down up enter{}", " down".repeat(count)));
        assert!(app.read_with(ui, |a, _| {
            let s = sheet(a);
            panel(a).draft.picker && s.visible(s.choices.len() - 1) && !s.visible(0)
        }));
        ui.simulate_keystrokes("enter");
        assert!(app.read_with(ui, |a, _| {
            let d = &panel(a).draft;
            !d.picker && d.mode.as_ref() == d.choices.last().map(|r| &r.0) && sheet(a).visible(0)
        }));
        ui.simulate_keystrokes("escape escape");
        assert!(app.read_with(ui, |a, _| a.rt.couch.active
            && a.rt.couch.sheet.is_none()
            && a.popup == D::None
            && a.rt.prefs.launch_settings.is_empty()));
    }

    #[gpui::test]
    fn profile_or_source_changes_invalidate_painted_launch_actions(cx: &mut TestAppContext) {
        let e = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        e.update(cx, |a, cx| {
            game_menu(a, cx);
            for profile in [false, true] {
                pick(a, 1, Edit::Open, cx);
                pick(a, 1, Edit::Toggle("-dx12"), cx);
                let id = sheet(a).id;
                let save = sheet(a)
                    .choices
                    .iter()
                    .position(|r| matches!(r.2, Order::Launch(_, Edit::Save)))
                    .unwrap();
                sheet(a).simulate_paint();
                if profile {
                    a.rt.profile_key += 1;
                } else {
                    a.games[0].sources[1].dir = r"D:\Games\Other".into();
                }
                a.couch_sheet_pick(id, Some(save), cx);
                assert!(a.rt.couch.sheet.is_none() && a.rt.prefs.launch_settings.is_empty());
                a.couch_input(Pad::X, cx);
            }
        });
    }
}
