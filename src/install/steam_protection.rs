//! Write guards only. Library discovery can still read Steam's metadata.
use super::{fs, Path, PathBuf, Result, PATH_ERROR};

const PROTECTED: &str = "DASH не изменяет служебные папки Steam и Windows. Выберите папку для игр.";

fn folded(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

// Keep the not-yet-created suffix when resolving an NTFS short directory name.
fn expand(path: &Path) -> Result<PathBuf> {
    if !path.as_os_str().as_encoded_bytes().contains(&b'~') {
        return Ok(path.to_owned());
    }
    let parent = path.ancestors().find(|p| p.exists()).ok_or(PATH_ERROR)?;
    let full = fs::canonicalize(parent).map_err(|_| PATH_ERROR)?;
    let full = full.to_str().ok_or(PATH_ERROR)?;
    Ok(Path::new(full.strip_prefix(r"\\?\").unwrap_or(full))
        .join(path.strip_prefix(parent).map_err(|_| PATH_ERROR)?))
}

fn game_tree(mut parts: std::path::Iter<'_>) -> bool {
    parts
        .next()
        .is_some_and(|p| p.eq_ignore_ascii_case("steamapps"))
        && parts
            .next()
            .is_some_and(|p| p.eq_ignore_ascii_case("common"))
}

fn reserved(path: &Path, root: bool) -> bool {
    let mut parts = path.iter();
    while let Some(part) = parts.next() {
        // A manifest can address an existing steamapps / steam-runtime
        // directory by a short name without going through the root picker.
        if part.as_encoded_bytes().contains(&b'~')
            && part
                .to_str()
                .and_then(|s| s.split_once('~'))
                .is_some_and(|(stem, n)| {
                    (stem.eq_ignore_ascii_case("STEAMA") || stem.eq_ignore_ascii_case("STEAM-"))
                        && !n.is_empty()
                        && n.bytes().all(|c| c.is_ascii_digit())
                })
        {
            return true;
        }
        if part.eq_ignore_ascii_case("steam-runtime") || part.eq_ignore_ascii_case("steam-runtime-repair") {
            return true;
        }
        if part.eq_ignore_ascii_case("steamapps")
            && !parts
                .clone()
                .next()
                .is_some_and(|p| p.eq_ignore_ascii_case("common"))
        {
            return true;
        }
        if part.eq_ignore_ascii_case("steam") {
            // Some publishers ship a Steam/ SDK subfolder in the game.
            // A standalone config/ or userdata/ is also valid game content.
            let next = parts.clone().next();
            if !game_tree(parts.clone())
                && (root
                    || next.is_some_and(|name| {
                        [
                            "config",
                            "userdata",
                            "appcache",
                            "package",
                            "depotcache",
                            "logs",
                            "dumps",
                            "steam.exe",
                            "steamui",
                            "bin",
                        ]
                        .iter()
                        .any(|key| name.eq_ignore_ascii_case(key))
                    }))
            {
                return true;
            }
        }
    }
    false
}

// Resolve system and custom client locations once per operation, never per
// manifest entry. Retain only restrictions beneath the selected game roots.
pub(super) struct Guard {
    nested: Vec<(PathBuf, bool)>,
}

impl Guard {
    pub(super) fn new(source: &Path, destination: Option<&Path>) -> Result<Self> {
        let mut protected = vec![
            (crate::library::local().join("Steam"), false),
            (crate::library::data_path().join("steam-runtime"), false),
            (crate::library::data_path().join("steam-runtime-repair"), false),
        ];
        if let Some(windows) = std::env::var_os("SystemRoot") {
            protected.push((PathBuf::from(windows), false));
        }
        for key in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(folder) = std::env::var_os(key) {
                let folder = PathBuf::from(folder);
                protected.push((folder.join("Steam"), true));
                protected.push((folder.join("Common Files/Steam"), false));
            }
        }
        #[cfg(not(any(test, feature = "previews")))]
        if let Some(steam) = crate::native::registered_steam_folder() {
            protected.push((steam, true));
        }
        Self::with_roots(source, destination, &protected)
    }

    fn with_roots(
        source: &Path,
        destination: Option<&Path>,
        protected: &[(PathBuf, bool)],
    ) -> Result<Self> {
        let mut nested = Vec::new();
        for root in std::iter::once(source).chain(destination.filter(|d| *d != source)) {
            let root = expand(root)?;
            if reserved(&root, true) {
                return Err(PROTECTED);
            }
            let root = folded(&root);
            for (client, allow_games) in protected.iter().filter(|(p, _)| p.is_absolute()) {
                let client = folded(&expand(client)?);
                if let Ok(rest) = root.strip_prefix(&client) {
                    if !allow_games || !game_tree(rest.iter()) {
                        return Err(PROTECTED);
                    }
                } else if let Ok(rest) = client.strip_prefix(&root) {
                    nested.push((rest.to_owned(), *allow_games));
                }
            }
        }
        Ok(Self { nested })
    }

    pub(super) fn check_change(&self, relative: &Path) -> Result<()> {
        if reserved(relative, false) {
            return Err(PROTECTED);
        }
        if !self.nested.is_empty() {
            let path = folded(relative);
            if path.as_os_str().as_encoded_bytes().contains(&b'~')
                || self.nested.iter().any(|(client, allow_games)| {
                    path.strip_prefix(client)
                        .is_ok_and(|rest| !allow_games || !game_tree(rest.iter()))
                })
            {
                return Err(PROTECTED);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::{tests::progress, Install, Target};

    #[test]
    fn steam_service_paths_are_not_game_roots_even_on_other_drives() {
        let protected = [
            (PathBuf::from(r"E:\Clients\Personal"), true),
            (PathBuf::from(r"C:\Local\Steam"), false),
            (PathBuf::from(r"C:\Windows"), false),
        ];
        let check = |path: &str| Guard::with_roots(Path::new(path), None, &protected);
        for path in [
            r"E:\Clients\Personal",
            r"e:\CLIENTS\personal\anything",
            r"E:\Clients\Personal\config\steamapps\common\Game",
            r"C:\Local\STEAM\steamapps\common\Game",
            r"C:\windows\System32",
            r"D:\DashLauncher\steam-runtime\package",
            r"D:\Steam",
            r"D:\sTeam\userData\42",
            r"D:\Steam\config",
            r"D:\Steam\appcache",
            r"D:\Steam\package",
            r"D:\Library\SteamApps",
            r"D:\Library\steamapps\common-old",
            r"D:\Library\steamapps\downloading\42",
            r"D:\Library\steamapps\workshop",
        ] {
            assert!(check(path).is_err(), "{path}");
        }
        for path in [
            "d:/Steam/SteamApps/common/Title",
            r"E:\Clients\Personal\SteamApps\Common\Title",
            r"E:\Clients\Personal Edition\Game",
            r"D:\SteamLibrary\steamapps\common\Game",
            r"D:\My Games\Steamworks",
        ] {
            assert!(check(path).is_ok(), "{path}");
        }
        let guard = check(r"E:\Clients").unwrap();
        for file in [
            "personal/config/a",
            "Steam/userdata/a",
            "steamapps/libraryfolders.vdf",
            "STEAMA~1/downloading/a",
        ] {
            assert!(guard.check_change(Path::new(file)).is_err(), "{file}");
        }
        for file in [
            "personal/steamapps/common/Title/a",
            "config/a",
            "Steam/steam_api64.dll",
        ] {
            assert!(guard.check_change(Path::new(file)).is_ok(), "{file}");
        }
    }

    #[test]
    fn protected_steam_install_stops_before_creating_the_stage() {
        let temp = tempfile::tempdir().unwrap();
        let client = temp.path().join("Steam");
        for target in [Target::Steam(42), Target::Epic("studio:item:game".into())] {
            let dir = client.join("config/Game");
            assert!(Install::new(target, dir, progress()).is_err());
            assert!(!client.exists());
        }
        let dir = client.join("steamapps/common/Game");
        let job = Install::new(Target::Steam(42), dir, progress()).unwrap();
        assert!(job.stage.is_dir());
    }
}
