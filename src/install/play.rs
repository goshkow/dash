//! Per-profile preferences. The selected installation determines the executable.
//! Only known game options may become additional command-line arguments.
use super::{
    key, options, steam, storage, Cx, Entry, Inventory, Launcher, Path, Record, Target, D,
};
use crate::{library::Prefs, messenger::Editor};
use gpui::{KeyDownEvent, Keystroke};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use steam_cm_protocol::friends::LaunchEntry;

pub(crate) const FLAGS: &[(&str, &str)] = &[
    ("-windowed", "В окне"),
    ("-novid", "Без заставки"),
    ("-dx12", "DirectX 12"),
];

const LANGUAGES: &[(&str, &str)] = &[
    ("ru", "Русский"),
    ("en", "English"),
    ("uk", "Українська"),
    ("de", "Deutsch"),
    ("es-ES", "Español"),
    ("es", "Español latinoamericano"),
    ("fr", "Français"),
    ("it", "Italiano"),
    ("pl", "Polski"),
    ("pt-BR", "Português do Brasil"),
    ("tr", "Türkçe"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("zh-CN", "简体中文"),
    ("zh-Hant", "繁體中文"),
];
pub(crate) fn epic_language(code: &str) -> Option<&'static str> {
    LANGUAGES.iter().find(|r| r.0 == code).map(|r| r.1)
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub mode: Option<String>,
    pub extra: String,
}

// Local games are not managed downloads. Keep their keys out of the
// installer registry, and bind options to a particular executable, not a title.
fn settings_id(target: &Target) -> String {
    let Target::File(path) = target else {
        return key(target);
    };
    let mut name = path.as_os_str().as_encoded_bytes().to_vec();
    for byte in &mut name {
        if *byte == b'/' {
            *byte = b'\\';
        }
        byte.make_ascii_lowercase();
    }
    format!("local-{}", super::identity_hash(&name))
}

fn local_exe(path: &Path) -> bool {
    path.is_absolute()
        && path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("exe"))
}

pub(crate) fn local_command(
    path: &Path,
    dir: &Path,
    settings: &Settings,
) -> Result<std::process::Command, &'static str> {
    if !local_exe(path) || path.parent() != Some(dir) || !path.is_file() {
        return Err("Не найден файл игры. Проверьте папку установки.");
    }
    let mut cmd = std::process::Command::new(path);
    let working_dir = crate::library::discovery::gog_working_dir(path, dir);
    cmd.current_dir(working_dir.as_deref().unwrap_or(dir))
        .args(options::parse(&settings.extra)?);
    cmd.envs(crate::native::steam_client::NO_OVERLAY_ENV.iter().copied());
    Ok(cmd)
}

pub(crate) fn read_settings<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<HashMap<String, Settings>, D::Error> {
    // Drop a malformed game setting without losing the rest of the profile.
    let mut list = HashMap::new();
    if let serde_json::Value::Object(rows) = serde_json::Value::deserialize(d)? {
        for (id, row) in rows {
            let Ok(s) = serde_json::from_value::<Settings>(row) else {
                continue;
            };
            if s.mode
                .as_ref()
                .is_some_and(|v| v.len() > 64 || !v.is_ascii() || v.chars().any(char::is_control))
                || options::parse(&s.extra).is_err()
            {
                continue;
            }
            // Older profiles may contain only an obsolete launcher choice.
            let local = s.mode.is_none()
                && id
                    .strip_prefix("local-")
                    .is_some_and(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()));
            if s != Settings::default()
                && (local || id.starts_with("steam-") || id.starts_with("epic-"))
            {
                list.insert(id, s);
            }
        }
    }
    Ok(list)
}

impl Prefs {
    pub(crate) fn play_settings(&self, target: &Target) -> Settings {
        self.launch_settings
            .get(&settings_id(target))
            .cloned()
            .unwrap_or_default()
    }
}

// Hash the executable, publisher arguments AND working directory. Display
// labels and ordering can change when Steam refreshes PICS or the UI language.
fn identity(entry: &Entry) -> String {
    let mut h = Sha256::new();
    for field in [&entry.exe, &entry.args, &entry.working] {
        h.update((field.len() as u64).to_le_bytes());
        h.update(field.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
fn available(entry: &Entry, dir: &Path, index: Option<&Inventory>) -> bool {
    if let Some(files) = index {
        let Ok(path) = entry.validate() else {
            return false;
        };
        if !files.contains_key(&path)
            && !files
                .keys()
                .any(|file| file.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
        {
            return false;
        }
    }
    entry.resolve(dir).is_some()
}
fn inventory(record: Option<&Record>) -> super::Result<Option<Inventory>> {
    record
        .filter(|r| !r.index.is_empty())
        .map(storage::read_index)
        .transpose()
}
pub(super) fn selected(
    rows: &[LaunchEntry],
    dir: &Path,
    record: Option<&Record>,
    id: &str,
) -> Option<Entry> {
    let choice = steam::launches(rows, None)
        .into_iter()
        .find(|e| identity(e) == id)?;
    let index = inventory(record).ok()?;
    available(&choice, dir, index.as_ref()).then_some(choice)
}

mod labels;

pub(crate) type Choices = Vec<(String, String)>;
fn variants(rows: &[LaunchEntry], dir: &Path, index: Option<&Inventory>) -> Choices {
    let mut list = Choices::new();
    for (row, entry) in steam::launch_rows(rows, None) {
        let id = identity(&entry);
        if list.iter().any(|v| v.0 == id) || !available(&entry, dir, index) {
            continue;
        }
        let label = labels::variant(row, &entry);
        let num = list.len() + 1;
        list.push((id, format!("{num}. {label}")));
    }
    list
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Scope {
    pub game: usize,
    pub source: usize,
    profile: u64,
    owner: Option<u64>,
    fingerprint: u64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edit {
    Open,
    Back,
    Reset,
    Clear,
    Paste,
    Save,
    Picker,
    Choose(usize),
    Toggle(&'static str),
}
#[derive(Default)]
pub(crate) struct Draft {
    pub editor: Editor,
    pub local_file: Option<String>,
    pub mode: Option<String>,
    pub choices: Choices,
    pub waiting: bool,
    // Closing this draft cancels its callback, even when the same source
    // is immediately reopened with a new set of installed files.
    scan: Option<gpui::Task<()>>,
    pub picker: bool,
    pub hint: Option<&'static str>,
}
impl Draft {
    pub(crate) fn edit(&mut self, edit: Edit) {
        self.hint = None;
        match edit {
            Edit::Open | Edit::Save | Edit::Paste => {}
            Edit::Back => self.picker = false,
            Edit::Clear => self.editor = Editor::default(),
            Edit::Reset => {
                self.mode = None;
                self.editor = Editor::default();
                self.picker = false;
            }
            Edit::Picker => self.picker = true,
            Edit::Choose(n) => {
                self.mode = if n == 0 {
                    None
                } else if let Some((id, _)) = self.choices.get(n - 1) {
                    Some(id.clone())
                } else {
                    return;
                };
                self.picker = false;
            }
            Edit::Toggle(flag) => self.toggle(flag),
        }
    }
    pub fn choice(&self) -> Option<&str> {
        match &self.mode {
            None => Some("По умолчанию"),
            Some(id) => self
                .choices
                .iter()
                .find(|r| r.0 == *id)
                .map(|r| r.1.as_str()),
        }
    }
    pub fn validation(&self) -> Option<&'static str> {
        if self.mode.is_some() && self.choice().is_none() {
            return Some(if self.waiting {
                "Проверяем доступные варианты…"
            } else {
                "Вариант недоступен. Выберите другой или сбросьте."
            });
        }
        options::parse(&self.editor.text).err()
    }
    pub fn active(&self, flag: &str) -> bool {
        self.editor
            .text
            .split_ascii_whitespace()
            .any(|arg| arg.eq_ignore_ascii_case(flag))
    }
    fn toggle(&mut self, flag: &str) {
        match options::toggle(&self.editor.text, flag) {
            Ok(next) => {
                self.editor.select_all();
                self.editor.replace(&next, options::MAX);
            }
            Err(error) => self.hint = Some(error),
        }
    }

    // Unlike chat input, never silently fold multiple lines into a command
    // line or discard control characters. Validate the whole replacement
    // before changing either the text or the user's selection.
    fn paste(&mut self, text: &str) {
        let text = text.trim_end_matches(['\r', '\n']);
        if text.trim().is_empty() {
            self.hint = Some("В буфере обмена нет текста");
            return;
        }
        if text.chars().nth(options::MAX).is_some() {
            self.hint = Some(options::TOO_LONG);
            return;
        }
        let mut candidate = self.editor.text.clone();
        candidate.replace_range(self.editor.range(), text);
        self.hint = options::parse(&candidate).err();
        if self.hint.is_none() {
            self.editor.replace(text, options::MAX);
        }
    }

    pub(crate) fn paste_clipboard(&mut self, cx: &mut Cx) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste(&text);
        } else {
            self.hint = Some("В буфере обмена нет текста");
        }
    }

    pub(crate) fn key(&mut self, key: &Keystroke, cx: &mut Cx) {
        if (key.modifiers.control && matches!(key.key.as_str(), "v" | "м"))
            || (key.modifiers.shift && key.key == "insert")
        {
            self.paste_clipboard(cx);
        } else {
            self.hint = (!self.editor.edit(key, options::MAX, cx)).then_some(options::TOO_LONG);
        }
    }
}
impl Launcher {
    pub(crate) fn play_scope(&self, i: usize, n: usize) -> Option<Scope> {
        let game = self.games.get(i)?;
        let src = game.sources.get(n)?;
        if !self.visible(game)
            || !match &src.target {
                Target::Steam(id) => *id > 0,
                Target::Epic(app) => !app.is_empty(),
                Target::File(file) => local_exe(file) && file.parent() == Some(src.dir.as_path()),
                Target::Xbox(_) => false,
            }
        {
            return None;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&game.uid, &src.target, &src.dir).hash(&mut h);
        Some(Scope {
            game: i,
            source: n,
            profile: self.rt.profile_key,
            owner: self.rt.preferred_owner(&src.target),
            fingerprint: h.finish(),
        })
    }
    pub(crate) fn reconcile_play(&mut self) {
        if self.popup == D::Artwork && matches!(self.artwork.parent, Some(D::LaunchOptions(_))) {
            return;
        }
        if let D::LaunchOptions(scope) = self.studio.shown_popup {
            // Keep the dismissed panel painted for its fade-out. A different
            // profile or reordered source invalidates it even during the fade.
            if self.popup == D::None && self.play_scope(scope.game, scope.source) == Some(scope) {
                return;
            }
        }
        if let D::LaunchOptions(scope) = self.popup {
            if self.play_scope(scope.game, scope.source) == Some(scope) && self.play_draft.is_some()
            {
                return;
            }
            self.popup = D::None;
        }
        self.play_draft = None;
    }
    pub(crate) fn load_play(&self, scope: Scope, cx: &Cx) -> (Draft, Option<gpui::Task<Choices>>) {
        let source = self.games[scope.game].sources[scope.source].clone();
        let settings = self.rt.prefs.play_settings(&source.target);
        let mut draft = Draft {
            mode: settings.mode,
            ..Default::default()
        };
        draft.editor.replace(&settings.extra, options::MAX);
        match &source.target {
            Target::File(path) => {
                draft.local_file = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned());
            }
            Target::Epic(_) => {
                draft.choices = LANGUAGES
                    .iter()
                    .map(|(code, name)| (code.to_string(), name.to_string()))
                    .collect();
            }
            Target::Steam(id) if !self.demo && source.dir.is_absolute() => {
                let rows = self
                    .rt
                    .all_steam()
                    .find(|a| Some(a.generation) == scope.owner && a.session.is_some())
                    .and_then(|a| a.games.as_ref())
                    .and_then(|games| games.iter().find(|g| g.appid == *id))
                    .map(|g| g.launch.clone())
                    .unwrap_or_default();
                if !rows.is_empty() {
                    draft.waiting = true;
                    let choices = cx.background_executor().spawn(async move {
                        let record =
                            Record::load(&source.target).filter(|r| r.directory == source.dir);
                        let Ok(index) = inventory(record.as_ref()) else {
                            return Choices::new();
                        };
                        variants(&rows, &source.dir, index.as_ref())
                    });
                    return (draft, Some(choices));
                }
            }
            _ => {}
        }
        (draft, None)
    }

    fn show_play_settings(&mut self, scope: Scope, cx: &mut Cx) {
        let (mut draft, scan) = self.load_play(scope, cx);
        if let Some(choices) = scan {
            draft.scan = Some(cx.spawn(async move |weak, cx| {
                let choices = choices.await;
                let _ = weak.update(cx, |app, cx| {
                    if (app.popup == D::LaunchOptions(scope)
                        || (app.popup == D::Artwork
                            && app.artwork.parent == Some(D::LaunchOptions(scope))))
                        && app.play_scope(scope.game, scope.source) == Some(scope)
                    {
                        if let Some(draft) = app.play_draft.as_mut().filter(|d| d.waiting) {
                            draft.waiting = false;
                            draft.choices = choices;
                            cx.notify();
                        }
                    }
                });
            }));
        }
        self.play_draft = Some(draft);
        self.popup = D::LaunchOptions(scope);
        self.editing = false;
    }

    pub(crate) fn edit_play(&mut self, scope: Scope, edit: Edit, cx: &mut Cx) {
        if self.rt.loading || self.play_scope(scope.game, scope.source) != Some(scope) {
            return;
        }
        if matches!(edit, Edit::Open) && self.popup == D::Sources(scope.game) {
            self.show_play_settings(scope, cx);
            return;
        }
        if self.popup != D::LaunchOptions(scope) {
            return;
        }
        let Some(mut draft) = self.play_draft.take() else {
            return;
        };
        match edit {
            Edit::Back if !draft.picker => self.popup = D::Sources(scope.game),
            Edit::Save if self.save_play(scope, &draft) => self.popup = D::Sources(scope.game),
            _ => {
                if edit == Edit::Paste && !draft.picker {
                    draft.paste_clipboard(cx);
                } else {
                    draft.edit(edit);
                }
                self.play_draft = Some(draft);
            }
        }
    }
    pub(crate) fn save_play(&mut self, scope: Scope, draft: &Draft) -> bool {
        if self.rt.loading
            || draft.picker
            || draft.validation().is_some()
            || self.play_scope(scope.game, scope.source) != Some(scope)
        {
            return false;
        }
        let target = &self.games[scope.game].sources[scope.source].target;
        let s = Settings {
            mode: draft.mode.clone(),
            extra: draft.editor.text.trim().to_owned(),
        };
        let id = settings_id(target);
        let settings = &mut self.rt.prefs.launch_settings;
        if s == Settings::default() {
            settings.remove(&id);
        } else {
            settings.insert(id, s);
        }
        self.save();
        true
    }
    pub(crate) fn play_key(&mut self, scope: Scope, event: &KeyDownEvent, cx: &mut Cx) {
        self.reconcile_play();
        if let Some(d) = self.play_draft.as_mut() {
            let key = &event.keystroke;
            match key.key.as_str() {
                "escape" if !event.is_held => self.edit_play(scope, Edit::Back, cx),
                "enter" if !event.is_held => self.edit_play(scope, Edit::Save, cx),
                _ if !d.picker => d.key(key, cx),
                _ => {}
            }
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Launch;
    use gpui::{AppContext, TestAppContext};
    use std::{fs, time::Instant};

    fn entries() -> Vec<LaunchEntry> {
        let row = |name: &str, args: &str| LaunchEntry {
            executable: "game.exe".into(),
            arguments: Some(args.into()),
            description: Some(name.into()),
            ..Default::default()
        };
        vec![
            row("Основная версия", "-dx11"),
            row("Vulkan", "-vulkan"),
            row("Vulkan", "-vulkan"),
            LaunchEntry {
                betakey: Some("beta".into()),
                ..row("Beta", "-test")
            },
            LaunchEntry {
                executable: "missing.exe".into(),
                ..row("Not installed", "")
            },
            LaunchEntry {
                oslist: Some("linux".into()),
                ..row("Linux", "-linux")
            },
            LaunchEntry {
                executable: "../outside.exe".into(),
                ..row("External", "")
            },
        ]
    }
    #[test]
    fn published_choice_survives_rename_and_order_but_not_removed_or_changed_entries() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path();
        fs::write(path.join("game.exe"), "local fixture").unwrap();
        let mut rows = entries();
        let choices = variants(&rows, path, None);
        assert_eq!(choices.len(), 2);
        let id = &choices[1].0;
        assert!(choices[1].1.contains("Vulkan"));
        rows[1].description = Some("Заголовок изменился".into());
        rows.truncate(2);
        rows.reverse();
        assert_eq!(selected(&rows, path, None, id).unwrap().args, "-vulkan");
        let mut index = Inventory::new();
        index.insert("another.exe".into(), (0, String::new()));
        assert!(variants(&rows, path, Some(&index)).is_empty());
        index.insert("GAME.EXE".into(), (0, String::new()));
        assert_eq!(variants(&rows, path, Some(&index)).len(), 2);
        rows[0].arguments = Some("-dx12".into());
        assert!(selected(&rows, path, None, id).is_none());
        assert!(selected(&rows, path, None, "game.exe").is_none());
        assert!(selected(&rows[1..], path, None, id).is_none());
        fs::remove_file(path.join("game.exe")).unwrap();
        assert!(selected(&entries(), path, None, id).is_none());
    }
    #[test]
    fn launch_options_paste_validates_selection_before_replacing_it() {
        let mut d = Draft::default();
        d.paste("-novid +fps_max 120\r\n");
        assert!(d.hint.is_none());
        let end = d.editor.text.len();
        d.editor.go(end - 3, true);
        for invalid in [
            "",
            "144\n-dx12",
            "1\0",
            "120 +exec bad",
            "9999",
            &"1".repeat(257),
        ] {
            d.paste(invalid);
            assert!(d.hint.is_some());
            assert_eq!(d.editor.text, "-novid +fps_max 120");
            assert_eq!(d.editor.range(), end - 3..end);
        }
        d.paste("144");
        assert_eq!(d.editor.text, "-novid +fps_max 144");
        assert!(d.hint.is_none() && d.validation().is_none());
    }

    #[gpui::test]
    fn launch_options_paste_button_shortcut_and_clear_leave_epic_language_intact(
        cx: &mut TestAppContext,
    ) {
        use gpui::{point, px, size, ClipboardItem, Modifiers};
        let (app, ui) = cx.add_window_view(|w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            let mut app = Launcher::new(focus, Instant::now());
            setup(&mut app);
            let scope = app.play_scope(0, 1).unwrap();
            app.edit_play(scope, Edit::Open, cx);
            app.edit_play(scope, Edit::Choose(1), cx);
            app
        });
        ui.simulate_resize(size(px(920.), px(600.)));
        let click = |x: f32, y: f32| point(px(x + 211.), px(y + 72.));
        app.update(ui, |_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("-dx12 -ResX=1920".into()));
        });
        ui.simulate_click(click(420., 222.), Modifiers::default());
        app.read_with(ui, |a, _| {
            assert_eq!(
                a.play_draft.as_ref().unwrap().editor.text,
                "-dx12 -ResX=1920"
            );
            assert!(a.rt.prefs.launch_settings.is_empty());
        });
        ui.simulate_click(click(320., 222.), Modifiers::default());
        app.read_with(ui, |a, _| {
            let draft = a.play_draft.as_ref().unwrap();
            assert!(draft.editor.text.is_empty());
            assert_eq!(draft.mode.as_deref(), Some("ru"));
        });
        ui.simulate_keystrokes("ctrl-v enter");
        app.read_with(ui, |a, _| {
            let s = a.rt.prefs.play_settings(&Target::Epic("game".into()));
            assert_eq!(s.mode.as_deref(), Some("ru"));
            assert_eq!(s.extra, "-dx12 -ResX=1920");
            assert!(a.rt.starting.is_empty() && a.rt.playing.is_empty());
        });
    }

    #[test]
    fn legacy_profile_and_malformed_settings_are_isolated() {
        let legacy: Prefs = serde_json::from_str(r#"{"start_page":2}"#).unwrap();
        assert!(legacy.launch_settings.is_empty());
        let loaded: Prefs = serde_json::from_str(
            r#"{"start_page":2,"launch_settings":{
                "steam-1":{"extra":"-novid"},
                "steam-2":{"extra":"-auth_login=other"},
                "steam-3":8,
                "steam-4":{"extra":false},
                "steam-5":{"steam_runtime":"direct"},
                "steam-6":{"steam_runtime":"visible_steam","mode":"legacy"},
                "steam-7":{"steam_runtime":"personal_steam","mode":"dx12","extra":"-windowed"},
                "steam-8":{"steam_runtime":"setup_steam","extra":"-dx12"},
                "steam-9":{"steam_runtime":false,"extra":"-novid"}
            }}"#,
        )
        .unwrap();
        assert_eq!(loaded.start_page, 2);
        assert_eq!(loaded.launch_settings.len(), 5);
        assert_eq!(loaded.play_settings(&Target::Steam(1)).extra, "-novid");
        assert!(!loaded.launch_settings.contains_key("steam-5"));
        let saved = serde_json::to_string(&loaded).unwrap();
        assert!(!saved.contains("steam_runtime"));
        let restored: Prefs = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            restored.play_settings(&Target::Steam(6)).mode.as_deref(),
            Some("legacy")
        );
        let choice = restored.play_settings(&Target::Steam(7));
        assert_eq!(choice.mode.as_deref(), Some("dx12"));
        assert_eq!(choice.extra, "-windowed");
        assert_eq!(restored.play_settings(&Target::Steam(8)).extra, "-dx12");
        assert_eq!(restored.play_settings(&Target::Steam(9)).extra, "-novid");
        assert!(loaded
            .play_settings(&Target::Epic("1".into()))
            .extra
            .is_empty());
    }
    fn setup(app: &mut Launcher) {
        app.rt = crate::runtime::Runtime::preview();
        app.motion = false;
        app.rt.prefs.top_nav = true;
        app.games[0].owned = true;
        app.games[0].sources = vec![
            Launch {
                target: Target::Steam(40),
                dir: r"D:\DASH\Game".into(),
                bytes: 100,
            },
            Launch {
                target: Target::Epic("game".into()),
                dir: r"D:\DASH\Second".into(),
                bytes: 100,
            },
        ];
        app.goto(crate::P::Games);
        app.popup = D::Sources(0);
    }
    #[gpui::test]
    fn local_settings_follow_only_the_selected_executable(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let file = dir.join("Проба DASH.exe");
        fs::write(&file, b"fixture").unwrap();
        app.update(cx, |a, cx| {
            setup(a);
            let selected = Target::File(file.clone());
            a.games[0].sources[0] = Launch {
                target: selected.clone(),
                dir: dir.into(),
                bytes: 7,
            };
            let scope = a.play_scope(0, 0).unwrap();
            let (mut draft, scan) = a.load_play(scope, cx);
            assert!(scan.is_none() && draft.choices.is_empty());
            assert_eq!(draft.local_file.as_deref(), Some("Проба DASH.exe"));
            draft.edit(Edit::Toggle("-windowed"));
            assert!(a.save_play(scope, &draft));
            let saved = serde_json::to_string(&a.rt.prefs).unwrap();
            let restored: Prefs = serde_json::from_str(&saved).unwrap();
            let settings = restored.play_settings(&selected);
            assert_eq!(settings.extra, "-windowed");
            for other in [
                Target::File(dir.join("other.exe")),
                Target::File(dir.join("copy").join("Проба DASH.exe")),
                Target::Steam(40),
                Target::Epic("game".into()),
            ] {
                assert!(restored.play_settings(&other).extra.is_empty());
            }
            let cmd = local_command(&file, dir, &settings).unwrap();
            assert_eq!(cmd.get_program(), file.as_os_str());
            assert_eq!(cmd.get_current_dir(), Some(dir));
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["-windowed"]);
            assert!(cmd.get_envs().any(|(key, _)| key == "SteamNoOverlayUI"));
            assert!(local_command(&file, &dir.join("other"), &settings).is_err());
            assert!(local_command(
                &file,
                dir,
                &Settings {
                    extra: "-shutdown".into(),
                    ..Default::default()
                },
            )
            .is_err());
            draft.edit(Edit::Reset);
            assert!(a.save_play(scope, &draft));
            assert!(a.rt.prefs.launch_settings.is_empty());
            a.games[0].sources[0].target = Target::Xbox("app-id".into());
            assert!(a.play_scope(0, 0).is_none());
            assert!(!a.save_play(scope, &draft));
        });
    }

    #[gpui::test]
    fn launch_draft_rejects_replaced_profile_and_reordered_sources(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            setup(a);
            let scope = a.play_scope(0, 0).unwrap();
            a.edit_play(scope, Edit::Open, cx);
            a.edit_play(scope, Edit::Toggle("-novid"), cx);
            a.rt.profile_key += 1;
            a.edit_play(scope, Edit::Save, cx);
            a.reconcile_play();
            assert!(a.play_draft.is_none() && a.rt.prefs.launch_settings.is_empty());
            a.popup = D::Sources(0);
            let fresh = a.play_scope(0, 0).unwrap();
            a.edit_play(fresh, Edit::Open, cx);
            a.edit_play(fresh, Edit::Toggle("-windowed"), cx);
            a.games[0].sources.swap(0, 1);
            a.edit_play(fresh, Edit::Save, cx);
            a.reconcile_play();
            assert!(a.play_draft.is_none() && a.rt.prefs.launch_settings.is_empty());
        })
    }

    #[gpui::test]
    fn launch_options_clicks_keep_both_stores_separate_and_only_save_on_confirmation(
        cx: &mut TestAppContext,
    ) {
        use gpui::{point, px, size, Modifiers};
        let (app, ui) = cx.add_window_view(|w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            let mut app = Launcher::new(focus, Instant::now());
            setup(&mut app);
            app
        });
        ui.simulate_resize(size(px(920.), px(600.)));
        let click = |x: f32, y: f32| point(px(x + 211.), px(y + 72.));
        ui.simulate_click(click(400., 164.), Modifiers::default());
        app.read_with(ui, |a, _| {
            assert!(matches!(a.popup,D::LaunchOptions(s) if s.source==0))
        });
        // Both stores now use the same height and action positions.
        ui.simulate_click(click(211., 320.), Modifiers::default());
        app.read_with(ui, |a, _| {
            assert!(a.play_draft.as_ref().is_some_and(|d| d.active("-novid")));
            assert!(a
                .rt
                .prefs
                .play_settings(&Target::Steam(40))
                .extra
                .is_empty());
        });
        ui.simulate_click(click(339., 406.), Modifiers::default());
        app.read_with(ui, |a, _| {
            assert_eq!(a.rt.prefs.play_settings(&Target::Steam(40)).extra, "-novid")
        });
        ui.simulate_click(click(400., 216.), Modifiers::default());
        ui.simulate_click(click(295., 140.), Modifiers::default());
        ui.simulate_click(click(280., 224.), Modifiers::default());
        ui.simulate_click(click(90., 320.), Modifiers::default());
        ui.simulate_keystrokes("enter");
        app.update(ui, |a, cx| {
            let p: Prefs =
                serde_json::from_slice(&serde_json::to_vec(&a.rt.prefs).unwrap()).unwrap();
            let epic = p.play_settings(&Target::Epic("game".into()));
            assert_eq!(epic.mode.as_deref(), Some("ru"));
            assert_eq!(epic.extra, "-windowed");
            assert_eq!(p.play_settings(&Target::Steam(40)).extra, "-novid");
            assert!(a.rt.starting.is_empty() && a.rt.playing.is_empty());
            let scope = a.play_scope(0, 1).unwrap();
            a.edit_play(scope, Edit::Open, cx);
            a.edit_play(scope, Edit::Reset, cx);
            a.edit_play(scope, Edit::Back, cx);
            assert_eq!(a.rt.prefs.launch_settings.len(), 2);
            a.edit_play(scope, Edit::Open, cx);
            a.edit_play(scope, Edit::Reset, cx);
            a.edit_play(scope, Edit::Save, cx);
            assert_eq!(a.rt.prefs.launch_settings.len(), 1);
        });
    }
}
