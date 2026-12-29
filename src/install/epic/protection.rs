//! Write guards only. EGL manifests remain usable as read-only discovery and
//! launch hints. A game with its own .egstore directory can still be updated.
use super::{fs, library, Path, Result, PATH_ERROR};

const PROTECTED: &str =
    "DASH не изменяет служебные папки Epic Games. Выберите папку для игр.";

pub(in crate::install) fn check_write_relative(path: &Path) -> Result<()> {
    for part in path.iter() {
        let name = part.to_str().ok_or(PATH_ERROR)?;
        if name.eq_ignore_ascii_case(".egstore") {
            return Err(PROTECTED);
        }
        // An existing directory may also be reachable via an NTFS 8.3 alias.
        // Do not allow a manifest to address EGL metadata by that spelling.
        if let Some((stem, number)) = name.split_once('~') {
            if stem.eq_ignore_ascii_case("EGSTOR")
                && !number.is_empty()
                && number.bytes().all(|v| v.is_ascii_digit())
            {
                return Err(PROTECTED);
            }
        }
    }
    Ok(())
}

fn client_path(path: &Path, program_data: Option<&Path>) -> bool {
    path.ancestors().any(|dir| {
        let Some(name) = dir.file_name() else {
            return false;
        };
        let parent = dir.parent().and_then(Path::file_name);
        name.eq_ignore_ascii_case("com.epicgames.eglv2")
            || name.eq_ignore_ascii_case("EpicGamesLauncher")
            || (name.eq_ignore_ascii_case("Epic")
                && dir.parent().zip(program_data).is_some_and(|(p, data)| {
                    library::discovery::same_folder(p, data)
                }))
            || (parent.is_some_and(|p| p.eq_ignore_ascii_case("Epic Games"))
                && (name.eq_ignore_ascii_case("Launcher")
                    || name.eq_ignore_ascii_case("Epic Online Services")))
    })
}

// Call after storage::check_root, which rejects reparse points and traversal.
pub(in crate::install) fn check_write_root(path: &Path) -> Result<()> {
    let data = std::env::var_os("ProgramData").map(std::path::PathBuf::from);
    let check = |dir: &Path| {
        check_write_relative(dir)?;
        if client_path(dir, data.as_deref()) {
            return Err(PROTECTED);
        }
        Ok(())
    };
    check(path)?;
    if path.to_string_lossy().contains('~') {
        // A new game subfolder need not exist yet. Expand the closest
        // existing parent rather than relying on a particular 8.3 suffix.
        let parent = path.ancestors().find(|p| p.exists()).ok_or(PATH_ERROR)?;
        let full = fs::canonicalize(parent).map_err(|_| PATH_ERROR)?;
        let name = full.to_str().ok_or(PATH_ERROR)?;
        check(Path::new(name.strip_prefix(r"\\?\").unwrap_or(name)))?;
    }
    Ok(())
}

// A valid root can be the parent of an EGL directory. Check the combined
// path before committing a journal, including those from previous versions.
pub(in crate::install) fn check_change(
    source: &Path,
    destination: Option<&Path>,
    relative: &Path,
) -> Result<()> {
    check_write_relative(relative)?;
    // Avoid allocating full paths or querying the filesystem for ordinary
    // payload files. Roots were already checked separately by the caller.
    if relative.iter().any(|part| {
        part.eq_ignore_ascii_case("Epic")
            || part.eq_ignore_ascii_case("EpicGamesLauncher")
            || part.eq_ignore_ascii_case("com.epicgames.eglv2")
            || part.eq_ignore_ascii_case("Launcher")
            || part.eq_ignore_ascii_case("Epic Online Services")
            || part.as_encoded_bytes().contains(&b'~')
    }) {
        check_write_root(&source.join(relative))?;
        if let Some(dir) = destination.filter(|dir| *dir != source) {
            check_write_root(&dir.join(relative))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_install_job_is_rejected_before_staging_or_creating_directories() {
        use crate::install::{tests::progress, Install, Target};
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("Epic Games/Game");
        let protected = game.join(".EgStore/unfinished");
        let target = Target::Epic("studio:item:game".into());
        assert!(Install::new(target.clone(), protected.clone(), progress()).is_err());
        assert!(!game.exists());
        fs::create_dir_all(&protected).unwrap();
        fs::write(protected.join("marker"), b"keep").unwrap();
        let job = Install::new(target, game, progress()).unwrap();
        assert!(job.stage.is_dir());
        assert_eq!(fs::read(protected.join("marker")).unwrap(), b"keep");
    }

    #[test]
    fn client_data_is_protected_but_game_directories_remain_usable() {
        let data = Some(Path::new(r"D:\Service Data"));
        for path in [
            r"d:\SERVICE DATA\Epic\UnrealEngineLauncher",
            r"C:\Users\Player\AppData\Local\com.epicgames.eglv2\settings",
            r"C:\Users\Player\AppData\Local\EPICGAMESLAUNCHER\Saved",
            r"D:\Epic Games\Launcher\Portal\Binaries",
            r"C:\Program Files (x86)\Epic Games\Epic Online Services",
        ] {
            assert!(client_path(Path::new(path), data), "{path}");
        }
        for path in [
            r"D:\Epic Games\Fortnite",
            r"D:\Games\Epic\Sample\Launcher",
            r"D:\Epic Games\Launcher Simulator",
            r"D:\Service Data\Epic Collection",
        ] {
            assert!(!client_path(Path::new(path), data), "{path}");
        }
    }
}
