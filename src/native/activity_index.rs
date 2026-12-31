//! External games are identified by an installed source. Never attribute all
//! copies of a title to a process, or use these observations as a file lock.
use crate::model::{Game, Launch, Target};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) struct Source {
    pub uid: String,
    pub target: Target,
    pub dir: PathBuf,
}

impl Source {
    pub(crate) fn new(uid: &str, launch: &Launch) -> Self {
        Self {
            uid: uid.to_owned(),
            target: launch.target.clone(),
            dir: launch.dir.clone(),
        }
    }

    pub(crate) fn matches(&self, uid: &str, launch: &Launch) -> bool {
        self.uid == uid && self.target == launch.target && self.dir == launch.dir
    }
}

pub(crate) type Active = HashSet<Source>;

pub(crate) fn normalized(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    let path = path.to_str()?.replace('/', "\\").to_lowercase();
    let path = if let Some(share) = path.strip_prefix(r"\\?\unc\") {
        PathBuf::from(format!(r"\\{share}"))
    } else {
        PathBuf::from(path.strip_prefix(r"\\?\").unwrap_or(&path))
    };
    (path.is_absolute()
        && path.parent().is_some()
        && !path
            .components()
            .any(|c| c == std::path::Component::ParentDir))
    .then_some(path)
}

// process_image already returns lowercase Win32 paths. Only verbatim paths
// need conversion before matching an installed directory or an exact EXE.
pub(super) fn image_path(path: &str) -> Option<Cow<'_, Path>> {
    if path.starts_with(r"\\?\") {
        normalized(Path::new(path)).map(Cow::Owned)
    } else {
        Some(Cow::Borrowed(Path::new(path)))
    }
}

/// A shortcut in a shared folder can only identify its exact executable.
pub(crate) fn is_dedicated_game_dir(dir: &Path) -> bool {
    normalized(dir).is_some_and(|path| dedicated(&path, profile_dir().as_deref()))
}

fn profile_dir() -> Option<PathBuf> {
    normalized(Path::new(&std::env::var_os("USERPROFILE")?))
}

fn dedicated(dir: &Path, profile: Option<&Path>) -> bool {
    let normal_count = dir
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .count();
    if normal_count < 2 || profile == Some(dir) {
        return false;
    }
    let leaf = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    const SHARED: &[&str] = &[
        "desktop",
        "downloads",
        "documents",
        "рабочий стол",
        "загрузки",
        "документы",
        "windows",
        "system32",
        "program files",
        "program files (x86)",
        "programdata",
        "temp",
        "tmp",
        "appdata",
        "users",
        "public",
        "games",
        "epic games",
        "xboxgames",
        "windowsapps",
        "steamapps",
        "common",
    ];
    !SHARED.contains(&leaf)
}

// None is a boundary: a shared installation, an exact-only source or Steam.
// It must stop a lookup even when a parent folder belongs to an Epic game.
type Paths = HashMap<PathBuf, Option<Source>>;

fn claim(paths: &mut Paths, path: PathBuf, owner: Option<Source>) {
    paths
        .entry(path)
        .and_modify(|previous| {
            if *previous != owner {
                *previous = None;
            }
        })
        .or_insert(owner);
}

#[derive(Default)]
pub(crate) struct Index {
    files: Paths,
    folders: Paths,
    // Only usable when every eligible game has an exact executable.
    names: Option<HashSet<String>>,
    count: usize,
}

impl Index {
    pub(crate) fn new(games: &[Game], xbox: &HashMap<Target, PathBuf>) -> Self {
        let profile = profile_dir();
        let steam: HashSet<_> = games
            .iter()
            .flat_map(|game| &game.sources)
            .filter(|s| matches!(s.target, Target::Steam(_)))
            .filter_map(|s| normalized(&s.dir))
            .collect();
        let under_steam = |path: &Path| {
            path.ancestors()
                .any(|dir| dir.ends_with("steamapps") || steam.contains(dir))
        };
        let mut files = Paths::new();
        let mut folders = Paths::new();
        for game in games {
            for launch in &game.sources {
                let dir = normalized(&launch.dir);
                let image = match &launch.target {
                    Target::File(path) => normalized(path),
                    Target::Xbox(_)
                        if !crate::library::discovery::xbox_launcher(&launch.target) =>
                    {
                        xbox.get(&launch.target)
                            .and_then(|p| normalized(p))
                            .filter(|p| dir.as_ref().is_some_and(|root| p.starts_with(root)))
                    }
                    _ => None,
                };
                if let Some(exe) = image.filter(|p| !under_steam(p)) {
                    claim(&mut files, exe, Some(Source::new(&game.uid, launch)));
                }
                if let Some(dir) = dir {
                    let epic = matches!(launch.target, Target::Epic(_))
                        && !under_steam(&dir)
                        && dedicated(&dir, profile.as_deref());
                    claim(
                        &mut folders,
                        dir,
                        epic.then(|| Source::new(&game.uid, launch)),
                    );
                }
            }
        }
        let exact = files.values().flatten().count();
        let epic = folders.values().flatten().count();
        let names = (epic == 0).then(|| {
            folders = Paths::new();
            files
                .iter()
                .filter(|(_, s)| s.is_some())
                .filter_map(|(p, _)| Some(p.file_name()?.to_str()?.to_owned()))
                .collect()
        });
        Self {
            files,
            folders,
            names,
            count: exact + epic,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.count == 0
    }

    // Toolhelp's filename can reject an unrelated process before OpenProcess.
    // Missing or truncated names still require a full image query.
    fn candidate(&self, name: &[u16]) -> bool {
        let Some(names) = &self.names else {
            return true;
        };
        let Some(end) = name.iter().position(|&c| c == 0) else {
            return true;
        };
        if end == 0 || end + 1 == name.len() {
            return true;
        }
        let Ok(name) = String::from_utf16(&name[..end]) else {
            return true;
        };
        name.contains(['/', '\\']) || names.contains(&name.to_lowercase())
    }

    fn identify(&self, image: &Path) -> Option<&Source> {
        if let Some(owner) = self.files.get(image) {
            return owner.as_ref();
        }
        if self.names.is_some() || helper(image) {
            return None;
        }
        for dir in image.ancestors().skip(1) {
            if dir.ends_with("steamapps") {
                return None;
            }
            if let Some(owner) = self.folders.get(dir) {
                return owner.as_ref();
            }
        }
        None
    }

    pub(crate) fn sample(&self) -> Active {
        let mut active = Active::new();
        if !self.is_empty() {
            super::any_process_image_if(
                |name| self.candidate(name),
                |_, path| {
                    if let Some(source) = image_path(path).and_then(|p| self.identify(&p)) {
                        active.insert(source.clone());
                    }
                    active.len() == self.count
                },
            );
        }
        active
    }
}

// Exact stem matches only. Game titles can themselves contain "crash" or
// "launcher", and explicitly registered executables take precedence.
pub(crate) fn helper(image: &Path) -> bool {
    matches!(
        image.file_stem().and_then(|s| s.to_str()),
        Some(
            "crashreportclient"
                | "crashreportclienteditor"
                | "crashreporter"
                | "crashhandler"
                | "crashsender"
                | "crashpad_handler"
                | "unitycrashhandler32"
                | "unitycrashhandler64"
                | "updater"
                | "uninstall"
                | "gamelaunchhelper"
                | "game_launch_helper"
                | "easyanticheat"
                | "easyanticheat_eos"
                | "epicwebhelper"
                | "unrealcefsubprocess"
                | "eosoverlayrenderer-win32-shipping"
                | "eosoverlayrenderer-win64-shipping"
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(uid: &'static str, target: Target, dir: impl Into<PathBuf>) -> Game {
        let mut game = Game::new(uid, uid, target.store(), (0, 0), 0, 'D', "", None, 0);
        game.sources.push(Launch {
            target,
            dir: dir.into(),
            bytes: 0,
        });
        game
    }

    fn epic(uid: &'static str, dir: &str) -> Game {
        game(uid, Target::Epic(uid.to_owned()), dir)
    }

    fn owner<'a>(index: &'a Index, image: &str) -> Option<&'a str> {
        Some(&index.identify(&normalized(Path::new(image))?)?.uid)
    }

    #[test]
    fn xbox_launcher_never_holds_the_in_game_session_open() {
        let launcher = Target::Xbox("microsoft.4297127d64ec6_8wekyb3d8bbwe!minecraft".into());
        let bedrock = Target::Xbox("Microsoft.MinecraftUWP_8wekyb3d8bbwe!Game".into());
        let games = [
            game("launcher", launcher.clone(), r"D:\XboxGames\Launcher"),
            game("game", bedrock.clone(), r"D:\XboxGames\Bedrock"),
        ];
        let helper = r"D:\XboxGames\Launcher\Minecraft.exe";
        let exe = r"D:\XboxGames\Bedrock\Minecraft.Windows.exe";
        let index = Index::new(
            &games,
            &HashMap::from([(launcher, helper.into()), (bedrock, exe.into())]),
        );
        assert_eq!(owner(&index, helper), None);
        assert_eq!(owner(&index, exe), Some("game"));
    }

    #[test]
    fn exact_sources_keep_their_identity_on_a_merged_row() {
        let dir = r"C:\Users\Player\Downloads";
        let file = Target::File(Path::new(dir).join("Game.exe"));
        let mut row = game("one", file, dir);
        let xbox = Target::Xbox("Family!Game".into());
        row.sources.push(Launch {
            target: xbox.clone(),
            dir: "D:/XboxGames/One/Content".into(),
            bytes: 0,
        });
        let exe = PathBuf::from(r"\\?\D:\XboxGames\One\Content\Bin\Game.exe");
        let games = [row];
        let index = Index::new(&games, &HashMap::from([(xbox.clone(), exe)]));
        let local = index
            .identify(Path::new(r"c:\users\player\downloads\game.exe"))
            .unwrap();
        let package = index
            .identify(Path::new(r"d:\xboxgames\one\content\bin\game.exe"))
            .unwrap();
        assert!(local.matches("one", &games[0].sources[0]));
        assert!(package.matches("one", &games[0].sources[1]));
        assert!(!package.matches("one", &games[0].sources[0]));
        assert!(!package.matches("two", &games[0].sources[1]));
        let mut moved = games[0].sources[1].clone();
        moved.dir = "E:/XboxGames/One/Content".into();
        assert!(!package.matches("one", &moved));
        for path in [
            "C:/Users/Player/Downloads/Tool.exe",
            "D:/Other/Game.exe",
            "D:/XboxGames/One/Content/GameLaunchHelper.exe",
        ] {
            assert_eq!(owner(&index, path), None);
        }
        let stale = HashMap::from([(xbox, moved.dir.join("Game.exe"))]);
        let index = Index::new(&games, &stale);
        assert_eq!(owner(&index, "E:/XboxGames/One/Content/Game.exe"), None);
    }

    #[test]
    fn deepest_epic_folder_wins_but_foreign_and_shared_roots_stop_lookup() {
        let games = [
            epic("one", "D:/Games/One/"),
            epic("nested", r"D:\Games\One\DLC"),
            epic("two", "D:/Games/One/Shared"),
            epic("three", "d:/games/one/shared"),
            game("steam", Target::Steam(42), "D:/Games/One/Imported"),
            game("xbox", Target::Xbox("A!B".into()), "D:/Games/One/Package"),
            game(
                "local",
                Target::File("D:/Games/One/Local/a.exe".into()),
                "D:/Games/One/Local",
            ),
        ];
        let index = Index::new(&games, &HashMap::new());
        assert_eq!(owner(&index, "D:/Games/One/Main.exe"), Some("one"));
        assert_eq!(
            owner(&index, "d:/games/ONE/DLC/Bin/Game.exe"),
            Some("nested")
        );
        assert_eq!(owner(&index, "D:/Games/One/Local/a.exe"), Some("local"));
        for path in [
            "D:/Games/One-more/game.exe",
            "D:/Games/One/Shared/Bin/game.exe",
            "D:/Games/One/Imported/Bin/game.exe",
            "D:/Games/One/Package/Bin/game.exe",
            "D:/Games/One/Local/b.exe",
            "D:/Games/One/SteamApps/common/Other/game.exe",
            "D:/Games/One/CrashReportClient.exe",
            "D:/Games/One/Updater.exe",
            "D:/Games/One/GameLaunchHelper.exe",
        ] {
            assert_eq!(owner(&index, path), None, "{path}");
        }
        assert_eq!(owner(&index, "D:/Games/One/CrashTeam.exe"), Some("one"));
    }

    #[test]
    fn shared_executables_and_steam_aliases_never_start_a_local_session() {
        let games = [
            game("a", Target::File("D:/Tools/Shared.exe".into()), "D:/Tools"),
            game("b", Target::File("d:/tools/shared.exe".into()), "D:/Tools"),
            game(
                "alias",
                Target::File("D:/Games/SteamCopy/Bin/game.exe".into()),
                "D:/Games/SteamCopy/Bin",
            ),
            game("steam", Target::Steam(42), "D:/Games/SteamCopy"),
            epic("alias-epic", "D:/Games/SteamCopy/DLC"),
            epic("platform", "D:/SteamApps/Common/SomeGame"),
            epic("shared", "C:/Users/Player/Downloads"),
            epic("relative", "Games/One"),
            epic("root", "D:/"),
        ];
        assert!(Index::new(&games, &HashMap::new()).is_empty());
        assert!(!super::super::active_any(&[Path::new("games/one"), Path::new("D:/")]));
    }

    #[test]
    fn exact_only_sample_finds_this_process_without_launching_anything() {
        let image = std::env::current_exe().unwrap();
        let parent = image.parent().unwrap().join(".");
        assert!(super::super::active_any(&[Path::new("games/one"), &parent]));
        let game = game("self", Target::File(image.clone()), image.parent().unwrap());
        let source = Source::new(&game.uid, &game.sources[0]);
        let index = Index::new(&[game], &HashMap::new());
        let mut other = [0u16; 260];
        for (out, c) in other.iter_mut().zip("unrelated.tool".encode_utf16()) {
            *out = c;
        }
        assert!(!index.candidate(&other));
        assert!(index.candidate(&[0; 260]));
        assert!(index.candidate(&[42; 260]));
        assert_eq!(index.sample(), Active::from([source]));
    }
}
