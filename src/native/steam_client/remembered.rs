//! A silent start must be able to resume the requested SteamID without
//! selecting an account. Steam alone performs the actual sign-in.
use std::{fs::OpenOptions, io::Read, os::windows::fs::OpenOptionsExt, path::Path};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use zeroize::Zeroizing;

const LIMIT: usize = 1024 * 1024;

pub(super) fn can_resume(root: &Path, owner: u64, registered: bool) -> bool {
    dash_cm::is_person(owner) && saved_owner(root, registered) == Some(owner)
}

pub(super) fn saved_owner(root: &Path, registered: bool) -> Option<u64> {
    #[cfg(not(any(test, feature = "previews")))]
    let selector = || {
        let (path, exe) = super::isolation::registration_paths().ok_or(())?;
        selector_for_root(
            root,
            registered,
            path.as_deref(),
            exe.as_deref(),
            || super::isolation::marked_root(root),
            || super::isolation::client_string("AutoLoginUser").map_err(|_| ()),
        )
    };
    #[cfg(any(test, feature = "previews"))]
    let selector = || {
        let _ = registered;
        Ok(None)
    };
    read_owner(root, selector)
}

// Steam may register DASH's own installation after its first sign-in.
// Read its account selector only when *every* available path points here.
// An unregistered module must never inherit the personal client's selector.
fn selector_for_root(
    root: &Path,
    registered: bool,
    dir: Option<&Path>,
    exe: Option<&Path>,
    marked: impl FnOnce() -> bool,
    read: impl FnOnce() -> Result<Option<String>, ()>,
) -> Result<Option<String>, ()> {
    use super::isolation::same;
    if dir.is_none() && exe.is_none() {
        return if registered { Err(()) } else { Ok(None) };
    }
    if dir.is_some_and(|p| !same(p, root))
        || exe.is_some_and(|p| {
            p.to_string_lossy().ends_with(['/', '\\']) || !same(p, &root.join("steam.exe"))
        })
        || (!registered && !marked())
    {
        return Err(());
    }
    read()
}

fn read_owner(
    root: &Path,
    mut selector: impl FnMut() -> Result<Option<String>, ()>,
) -> Option<u64> {
    let before = selector().ok()?;
    let config = root.join("config");
    if !crate::install::is_local_folder(&config) {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(config.join("loginusers.vdf"))
        .ok()?;
    let info = crate::install::file_info(&file).ok()?;
    let size = info.nFileSizeLow as usize;
    if info.nNumberOfLinks != 1
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.nFileSizeHigh != 0
        || !(1..=LIMIT).contains(&size)
    {
        return None;
    }
    let mut raw = Zeroizing::new(String::with_capacity(size + 1));
    if file.take(size as u64 + 1).read_to_string(&mut raw).ok()? != size {
        return None;
    }
    let selected = saved_selection(&raw, before.as_deref())?;
    (selector().ok()? == before).then_some(selected)
}

// Older clients mark MostRecent + AllowAutoLogin. Newer clients can instead
// write AutoLogin and select AccountName in HKCU. Do not infer the owner
// from the order of the rows, timestamps, or just RememberPassword.
fn saved_selection(raw: &str, selector: Option<&str>) -> Option<u64> {
    const FLAGS: [&str; 4] = [
        "MostRecent",
        "RememberPassword",
        "AllowAutoLogin",
        "AutoLogin",
    ];
    let selector = selector.filter(|name| !name.trim().is_empty());
    let kv = keyvalues_parser::parse(raw.strip_prefix('\u{feff}').unwrap_or(raw)).ok()?;
    if !kv.bases.is_empty() || !kv.key.eq_ignore_ascii_case("users") {
        return None;
    }
    let users = kv.value.get_obj()?;
    let mut found = None;
    let mut matched = false;
    for (key, rows) in users.iter() {
        let Ok(id) = key.parse::<u64>() else {
            continue;
        };
        if !dash_cm::is_person(id) || key.as_ref() != id.to_string() {
            return None;
        }
        let [row] = rows.as_slice() else {
            continue;
        };
        let Some(row_obj) = row.get_obj() else {
            continue;
        };
        let mut flags = [None; 4];
        let mut account = None;
        for (name, values) in row_obj.iter() {
            if name.eq_ignore_ascii_case("AccountName") {
                let [value] = values.as_slice() else {
                    return None;
                };
                if account.replace(value.get_str()?).is_some() {
                    return None;
                }
                continue;
            }
            let Some(i) = FLAGS.iter().position(|f| name.eq_ignore_ascii_case(f)) else {
                continue;
            };
            let [value] = values.as_slice() else {
                return None;
            };
            let enabled = match value.get_str()? {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            if flags[i].replace(enabled).is_some() {
                return None;
            }
        }
        let [recent, remember, allow, auto] = flags;
        if let Some(name) = selector {
            if !name.eq_ignore_ascii_case(account?) {
                if recent == Some(true) {
                    return None;
                }
                continue;
            }
            if matched {
                return None;
            }
            matched = true;
            if remember == Some(true)
                && recent != Some(false)
                && allow != Some(false)
                && auto != Some(false)
                && (allow == Some(true) || auto == Some(true))
            {
                if found.replace(id).is_some() {
                    return None;
                }
                continue;
            }
            return None;
        }
        let legacy = recent == Some(true) && allow == Some(true);
        let explicit = auto == Some(true) && users.len() == 1;
        if remember == Some(true)
            && recent != Some(false)
            && allow != Some(false)
            && auto != Some(false)
            && (legacy || explicit)
        {
            if found.replace(id).is_some() {
                return None;
            }
        } else if recent == Some(true) || (recent.is_none() && users.len() > 1) {
            return None;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const OWNER: u64 = 0x0110_0001_0000_0012;
    const FLAGS: &str = r#""MostRecent" "1" "RememberPassword" "1" "AllowAutoLogin" "1""#;

    #[test]
    fn managed_selector_requires_its_own_consistent_registration() {
        let root = Path::new(r"D:\DASH\steam-runtime");
        let binary = Path::new("d:/dash/steam-runtime/STEAM.exe");
        let name = || Ok(Some("Second".to_owned()));
        for (dir, exe) in [
            (Some(root), Some(binary)),
            (None, Some(binary)),
            (Some(root), None),
        ] {
            assert_eq!(
                selector_for_root(root, false, dir, exe, || true, name),
                name()
            );
            assert!(selector_for_root(root, false, dir, exe, || false, || unreachable!()).is_err());
            assert_eq!(
                selector_for_root(root, true, dir, exe, || unreachable!(), name),
                name()
            );
        }
        let never = || unreachable!();
        assert_eq!(
            selector_for_root(root, false, None, None, never, || unreachable!()),
            Ok(None)
        );
        assert!(selector_for_root(root, true, None, None, never, || unreachable!()).is_err());
        let other = Path::new(r"C:\Steam");
        for (dir, exe) in [
            (Some(other), Some(binary)),
            (Some(root), Some(Path::new(r"C:\Steam\steam.exe"))),
            (
                Some(root),
                Some(Path::new(r"D:\DASH\steam-runtime\steam.exe\")),
            ),
        ] {
            assert!(selector_for_root(root, false, dir, exe, never, || unreachable!()).is_err());
            assert!(selector_for_root(root, true, dir, exe, never, || unreachable!()).is_err());
        }
    }

    #[test]
    fn managed_owner_revalidates_the_active_name_without_rewriting_any_account() {
        let root = tempfile::tempdir().unwrap();
        let other = OWNER + 1;
        let config = root.path().join("config");
        fs::create_dir(&config).unwrap();
        let path = config.join("loginusers.vdf");
        let raw = format!(
            r#""users" {{
            "{OWNER}" {{ "AccountName" "one" "AutoLogin" "1" "RememberPassword" "1" }}
            "{other}" {{ "AccountName" "two" "AutoLogin" "1" "RememberPassword" "1" }}
        }}"#
        );
        fs::write(&path, &raw).unwrap();
        let inspect = |first: &str, second: &str| {
            let mut names = [first, second].into_iter();
            read_owner(root.path(), || {
                selector_for_root(
                    root.path(),
                    false,
                    Some(root.path()),
                    None,
                    || true,
                    || Ok(names.next().map(str::to_owned)),
                )
            })
        };
        assert_eq!(inspect("two", "two"), Some(other));
        assert_eq!(inspect("one", "one"), Some(OWNER));
        assert_eq!(inspect("one", "two"), None);
        assert_eq!(inspect("other", "other"), None);
        assert_eq!(read_owner(root.path(), || Ok(None)), None);
        assert_eq!(fs::read_to_string(path).unwrap(), raw);
    }

    #[test]
    fn modern_login_without_most_recent_or_allow_auto_login() {
        let vdf = format!(
            r#""users" {{ "{OWNER}" {{ "AccountName" "Local" "AutoLogin" "1" "PersonaName" "Title" "RememberPassword" "1" "WantsOfflineMode" "0" }} }}"#
        );
        assert_eq!(saved_selection(&vdf, Some("local")), Some(OWNER));
        assert_eq!(saved_selection(&vdf, None), Some(OWNER));
        for name in ["", "other", "Title"] {
            assert_eq!(saved_selection(&vdf, Some(name)), if name.is_empty() { Some(OWNER) } else { None });
        }
        for field in [
            r#""AutoLogin" "0""#,
            r#""AllowAutoLogin" "0" "AutoLogin" "1""#,
            r#""MostRecent" "0" "AutoLogin" "1""#,
            r#""ACCOUNTNAME" "local" "AutoLogin" "1""#,
            "",
        ] {
            assert_eq!(
                saved_selection(&vdf.replace(r#""AutoLogin" "1""#, field), Some("local")),
                None
            );
        }
        assert_eq!(
            saved_selection(&vdf.replace("RememberPassword", "other"), Some("local")),
            None
        );
    }

    #[test]
    fn multiple_modern_logins_need_one_unambiguous_name() {
        let other = OWNER + 1;
        let vdf = format!(
            r#""users" {{ "{OWNER}" {{ "AccountName" "one" "AutoLogin" "1" "RememberPassword" "1" }} "{other}" {{ "AccountName" "two" "AutoLogin" "1" "RememberPassword" "1" }} }}"#
        );
        assert_eq!(saved_selection(&vdf, Some("TWO")), Some(other));
        assert_eq!(saved_selection(&vdf, Some("one")), Some(OWNER));
        assert_eq!(saved_selection(&vdf, None), None);
        assert_eq!(
            saved_selection(&vdf.replace("two", "ONE"), Some("one")),
            None
        );
        assert_eq!(
            saved_selection(
                &vdf.replace(r#""two""#, r#""two" "MostRecent" "1""#),
                Some("one")
            ),
            None
        );
    }

    #[test]
    fn only_the_unique_recent_owner_with_explicit_saved_login_can_resume() {
        let other = OWNER + 1;
        let allowed =
            |body: &str| saved_selection(&format!(r#""users" {{ {body} }}"#), None) == Some(OWNER);
        let row = format!(r#""{OWNER}" {{ {FLAGS} }}"#);
        assert!(allowed(&row));
        assert!(allowed(&format!(
            r#""{other}" {{ "MostRecent" "0" }} "{OWNER}" {{ {FLAGS} "AutoLogin" "1" }}"#
        )));
        for key in ["MostRecent", "RememberPassword", "AllowAutoLogin"] {
            let field = format!(r#""{key}" "1""#);
            assert!(!allowed(&row.replace(&field, "")));
            assert!(!allowed(&row.replace(&field, &format!(r#""{key}" "0""#))));
        }
        for extra in [
            r#""AutoLogin" "0""#,
            r#""AutoLogin" "true""#,
            r#""AutoLogin" "1" "AutoLogin" "1""#,
            r#""AllowAutoLogin" "1""#,
            r#""rememberpassword" "0""#,
            r#""MOSTRECENT" "1""#,
            r#""AutoLogin" {}"#,
        ] {
            assert!(!allowed(&format!(r#""{OWNER}" {{ {FLAGS} {extra} }}"#)));
        }
        assert!(!allowed(&format!("{row} {row}")));
        assert!(!allowed(&format!(r#"{row} "{other}" {{ {FLAGS} }}"#)));
        assert!(!allowed(&format!(
            r#"{row} "0{OWNER}" {{ "MostRecent" "0" }}"#
        )));
        assert!(!allowed(&format!(
            r#"{row} "{other}" {{ "MostRecent" "bad" }}"#
        )));
        assert!(!allowed(&format!(r#""{other}" {{ {FLAGS} }}"#)));
        assert!(!allowed(""));
        assert!(!allowed("malformed"));
        assert!(saved_selection(&format!(r#"#base "other" "users" {{ {row} }}"#), None).is_none());
    }

    #[test]
    fn resume_reads_only_a_bounded_single_link_fixture_without_modifying_it() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        let path = config.join("loginusers.vdf");
        assert!(!can_resume(root.path(), OWNER, false));
        fs::create_dir(&config).unwrap();
        let raw = format!(r#""users" {{ "{OWNER}" {{ {FLAGS} }} }}"#);
        fs::write(&path, vec![b' '; LIMIT + 1]).unwrap();
        assert!(!can_resume(root.path(), OWNER, false));
        fs::write(&path, [0xff]).unwrap();
        assert!(!can_resume(root.path(), OWNER, false));
        fs::write(&path, &raw).unwrap();
        assert!(can_resume(root.path(), OWNER, false));
        assert!(!can_resume(root.path(), OWNER + 1, false));
        assert!(!can_resume(root.path(), 0, false));
        fs::hard_link(&path, root.path().join("second-link")).unwrap();
        assert!(!can_resume(root.path(), OWNER, false));
        assert_eq!(fs::read_to_string(path).unwrap(), raw);
    }
}
