//! Steam's unfinished transfer is an optional source, never a destination.
//! Steam can change it at any time. Verify every chunk against the new depot.
use super::{fs, installed_source, is_local_folder, relative, Path, PathBuf};
use std::{io::Read, os::windows::io::AsRawHandle};
use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

pub(super) const MAX_MANIFEST: u64 = 4 * 1024 * 1024;

// installed_source validates the depot path, rejects links and opens read-only
// with normal Windows sharing. Check the actual handle too: an ancestor could
// have been replaced between validating its attributes and opening the file.
pub(super) fn source(base: &Path, rel: &Path) -> Option<fs::File> {
    let file = installed_source(base, rel.to_str()?).ok()??;
    let canon_base = fs::canonicalize(base).ok()?;
    let canon_base = canon_base
        .to_str()?
        .strip_prefix(r"\\?\")
        .unwrap_or(canon_base.to_str()?);
    let expected = Path::new(canon_base).join(rel).to_str()?.replace('/', "\\");
    let needed = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), std::ptr::null_mut(), 0, 0)
    } as usize;
    if needed == 0 || needed > 32768 {
        return None;
    }
    let mut buf = vec![0u16; needed + 1];
    let n = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buf.as_mut_ptr(),
            buf.len().try_into().ok()?,
            0,
        )
    } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let actual = String::from_utf16(&buf[..n]).ok()?;
    actual
        .strip_prefix(r"\\?\")?
        .eq_ignore_ascii_case(&expected)
        .then_some(file)
}

// An update knows the precise common directory. A fresh DASH install can
// also reuse an unfinished transfer from a different disk. In that case the
// authenticated AppID and the ACF identify the only permitted input tree.
pub(super) fn find(game_dir: &Path, appid: u32) -> Option<PathBuf> {
    find_with(game_dir, appid, || {
        super::library::Sources::detect().steam_libraries()
    })
}

pub(super) fn steamapps(game_dir: &Path) -> Option<&Path> {
    let common = game_dir.parent()?;
    let apps = common.parent()?;
    (common.file_name()?.eq_ignore_ascii_case("common")
        && apps.file_name()?.eq_ignore_ascii_case("steamapps"))
    .then_some(apps)
}

// A custom DASH destination can also have a steamapps ancestor. Register
// a library with the client only for an actual installed copy of this AppID.
pub(super) fn installed_copy(game_dir: &Path, appid: u32) -> bool {
    steamapps(game_dir).is_some() && super::library::installed_build(game_dir, appid).is_some()
}

fn find_with(
    game_dir: &Path,
    appid: u32,
    libraries: impl FnOnce() -> Vec<PathBuf>,
) -> Option<PathBuf> {
    // A missing or mismatched ACF in an identified Steam library is final.
    // Falling back by AppID alone would bypass the installdir check.
    if steamapps(game_dir).is_some() {
        return root(game_dir, appid);
    }
    find_in(libraries(), appid)
}

fn find_in(roots: Vec<PathBuf>, appid: u32) -> Option<PathBuf> {
    let mut matches = roots
        .into_iter()
        .filter_map(|root| declared(&root.join("steamapps"), appid, None));
    let dir = matches.next()?;
    matches.next().is_none().then_some(dir)
}

pub(super) fn root(game_dir: &Path, appid: u32) -> Option<PathBuf> {
    let apps = steamapps(game_dir)?;
    let name = game_dir.file_name()?.to_str()?;
    if matches!(appid, 0 | u32::MAX) || relative(name).is_err() || !is_local_folder(game_dir) {
        return None;
    }
    declared(apps, appid, Some(name))
}

fn declared(apps: &Path, appid: u32, name: Option<&str>) -> Option<PathBuf> {
    if matches!(appid, 0 | u32::MAX) {
        return None;
    }
    let id = appid.to_string();
    let dir = apps.join("downloading").join(&id);
    if !is_local_folder(&dir) {
        return None;
    }
    // Unlike installed_build, a partial first install need not have an
    // installed flag or build number. Require unambiguous top-level identity.
    let file = source(apps, Path::new(&format!("appmanifest_{id}.acf")))?;
    let mut text = String::new();
    if file.take(MAX_MANIFEST + 1).read_to_string(&mut text).ok()? as u64 > MAX_MANIFEST {
        return None;
    }
    let kv = keyvalues_parser::parse(text.trim_start_matches('\u{feff}')).ok()?;
    if !kv.key.eq_ignore_ascii_case("AppState") || !kv.bases.is_empty() {
        return None;
    }
    let fields = kv.value.get_obj()?;
    let field = |key: &str| {
        let mut values = fields
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(key))
            .flat_map(|(_, rows)| rows.iter());
        let value = values.next()?.get_str()?;
        values.next().is_none().then_some(value)
    };
    let folder = field("installdir")?;
    if field("appid")? != id
        || folder.contains(['/', '\\'])
        || relative(folder).ok()?.components().count() != 1
        || name.is_some_and(|n| !n.eq_ignore_ascii_case(folder))
    {
        return None;
    }
    Some(dir)
}

pub(super) fn open(root: &Path, rel: &Path) -> Option<fs::File> {
    let downloading = root.parent()?;
    let id = root.file_name()?.to_str()?;
    let appid = id.parse::<u32>().ok()?;
    if matches!(appid, 0 | u32::MAX)
        || appid.to_string() != id
        || !downloading.file_name()?.eq_ignore_ascii_case("downloading")
        || !downloading
            .parent()?
            .file_name()?
            .eq_ignore_ascii_case("steamapps")
        || !is_local_folder(root)
    {
        return None;
    }
    source(root, rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const ACF: &str = r#""AppState" {
        "appid" "252490"
        "installdir" "Rust"
        "StateFlags" "1026"
        "UserConfig" { "appid" "7" }
    }"#;

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let apps = tmp.path().join("steamapps");
        let game = apps.join("common/Rust");
        let dir = apps.join("downloading/252490");
        let manifest = apps.join("appmanifest_252490.acf");
        fs::create_dir_all(&game).unwrap();
        fs::create_dir_all(dir.join("data")).unwrap();
        fs::write(&manifest, ACF).unwrap();
        fs::write(dir.join("data/a.pak"), b"chunk").unwrap();
        (tmp, game, dir, manifest)
    }

    #[test]
    fn steam_library_registration_requires_the_matching_installed_copy() {
        let (tmp, game, _, manifest) = fixture();
        assert!(!installed_copy(&game, 252490));
        let installed = r#""AppState"
        {
            "appid" "252490"
            "installdir" "Rust"
            "StateFlags" "4"
            "buildid" "123"
        }"#;
        fs::write(&manifest, installed).unwrap();
        assert!(installed_copy(&game, 252490));
        assert!(!installed_copy(&game, 42));
        let unrelated = tmp.path().join("steamapps/common/Other");
        let nested = unrelated.join("common/Rust");
        fs::create_dir_all(&nested).unwrap();
        fs::write(unrelated.join("appmanifest_252490.acf"), installed).unwrap();
        assert!(!installed_copy(&nested, 252490));
        fs::write(manifest, installed.replace("Rust", "Elsewhere")).unwrap();
        assert!(!installed_copy(&game, 252490));
    }

    #[test]
    fn steam_partial_fresh_dash_install_finds_only_a_unique_matching_library() {
        let (one, game, dir, file) = fixture();
        let (two, _, _, _) = fixture();
        // An incomplete initial download needn't have published a game yet.
        fs::remove_dir(&game).unwrap();
        let a = one.path().to_owned();
        let b = two.path().to_owned();
        assert_eq!(
            find_with(&a.join("DASH Games/252490"), 252490, || vec![a.clone()]),
            Some(dir)
        );
        assert!(find_in(vec![a.clone(), b], 252490).is_none());
        assert!(find_in(vec![a.clone()], 12).is_none());
        fs::write(file, ACF.replace("Rust", "nested/folder")).unwrap();
        assert!(find_in(vec![a], 252490).is_none());
    }

    #[test]
    fn steam_partial_is_read_only_and_does_not_block_steam_writes_or_renames() {
        let (_tmp, game, dir, _) = fixture();
        let selected = root(&game, 252490).unwrap();
        assert_eq!(selected, dir);
        let rel = Path::new("data/a.pak");
        let mut handle = open(&selected, rel).unwrap();
        let mut contents = String::new();
        handle.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "chunk");
        assert!(handle.write_all(b"bad").is_err());
        fs::write(dir.join(rel), b"changed").unwrap();
        fs::rename(dir.join(rel), dir.join("replaced")).unwrap();
        assert!(open(&selected, rel).is_none());
        assert_eq!(fs::read(dir.join("replaced")).unwrap(), b"changed");
    }

    #[test]
    fn steam_partial_requires_the_exact_game_and_unique_manifest_identity() {
        let (tmp, game, dir, manifest) = fixture();
        let local = || find_with(&game, 252490, || panic!("unexpected library search"));
        assert_eq!(local().as_deref(), Some(dir.as_path()));
        assert!(root(&game, 0).is_none());
        assert!(root(&game, 7).is_none());
        let other = tmp.path().join("steamapps/elsewhere/Rust");
        fs::create_dir_all(&other).unwrap();
        assert!(root(&other, 252490).is_none());
        for bad in [
            ACF.replace("AppState", "Other"),
            ACF.replace("252490", "42"),
            ACF.replace("Rust", "Elsewhere"),
            ACF.replace("Rust", "../Rust"),
            ACF.replace("UserConfig", "AppID"),
            ACF.replace(r#""StateFlags" "1026""#, r#""InstallDir" "Rust""#),
        ] {
            fs::write(&manifest, bad).unwrap();
            assert!(root(&game, 252490).is_none());
            assert!(local().is_none());
        }
        fs::write(&manifest, ACF).unwrap();
        fs::hard_link(&manifest, dir.join("alias")).unwrap();
        assert!(root(&game, 252490).is_none());
        assert!(local().is_none());
    }

    #[test]
    fn steam_partial_rejects_escapes_shared_files_and_replaced_parents() {
        let (tmp, game, dir, manifest) = fixture();
        let selected = root(&game, 252490).unwrap();
        for bad in [
            "../252490/data/a.pak",
            "data/a.pak:stream",
            "data",
            "new/file",
        ] {
            assert!(open(&selected, Path::new(bad)).is_none());
        }
        assert!(open(&selected, &manifest).is_none());
        assert!(open(&game, Path::new("data/a.pak")).is_none());
        assert!(!dir.join("new").exists());
        let rel = Path::new("data/a.pak");
        let alias = tmp.path().join("alias");
        fs::hard_link(dir.join(rel), &alias).unwrap();
        assert!(open(&selected, rel).is_none());
        fs::remove_file(alias).unwrap();
        let outside = tmp.path().join("outside");
        fs::rename(dir.join("data"), &outside).unwrap();
        if std::os::windows::fs::symlink_dir(&outside, dir.join("data")).is_ok() {
            assert!(open(&selected, rel).is_none());
        }
    }
}
