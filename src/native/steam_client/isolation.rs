//! A Win32 desktop separates windows, never HKCU, Shell folders, or Steam IPC.
//! Don't start another copy in a profile already used by a personal client.
use super::*;
mod publisher;

pub(crate) const CONFLICT: &str = "Не удалось найти доступную установку Steam для этой игры.";
const MARKER: &str = "dash-first-client.v1";
const FRESH: &str = "dash-first-install.v1";
const FRESH_BYTES: &[u8; 12] = b"fresh-setup1";

fn read_marker(root: &Path, name: &str, expected: &[u8; 12]) -> bool {
    use std::{io::Read, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
    let Ok(mut file) = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root.join(name))
    else {
        return false;
    };
    let mut bytes = [0; 12];
    crate::install::file_info(&file).is_ok_and(|info| {
        info.nNumberOfLinks == 1 && info.nFileSizeHigh == 0 && info.nFileSizeLow == 12
    }) && file.read_exact(&mut bytes).is_ok()
        && &bytes == expected
}

fn marker(root: &Path) -> bool {
    read_marker(root, MARKER, b"fresh-client")
}

// Setup alone proves neither an account nor a running client. Steam must
// subsequently register this exact installation before its first sign-in
// can be recognised. Never infer a registration from the shared data folder.
fn registered_fresh(root: &Path, dir: Option<&Path>, exe: Option<&Path>) -> bool {
    (dir.is_some() || exe.is_some())
        && dir.is_none_or(|p| same(p, root))
        && exe.is_none_or(|p| {
            !p.to_string_lossy().ends_with(['/', '\\']) && same(p, &root.join("steam.exe"))
        })
        && crate::install::is_local_folder(root)
        && read_marker(root, FRESH, FRESH_BYTES)
}

pub(super) fn marked_root(root: &Path) -> bool {
    valid_layout(root, &crate::library::local())
        && (marker(root)
            || registration_paths().is_some_and(|(dir, exe)| {
                registered_fresh(root, dir.as_deref(), exe.as_deref())
            }))
}

fn occupied(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(e) if e.kind()==std::io::ErrorKind::NotFound)
}

#[allow(dead_code)]
fn conflict(
    managed: &Path,
    registered: Option<&Path>,
    system_install: bool,
    personal_data: bool,
    first_client: bool,
) -> bool {
    let own = registered.is_some_and(|p| same(p, managed));
    system_install || (registered.is_some() && !own) || ((personal_data || own) && !first_client)
}
pub(super) fn same(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

fn registry_string(buffer: &[u16], bytes: u32) -> Result<String, &'static str> {
    if bytes % 2 != 0 {
        return Err(CONFLICT);
    }
    let value = buffer
        .get(..bytes as usize / 2)
        .and_then(|s| s.strip_suffix(&[0]))
        .filter(|s| !s.contains(&0))
        .ok_or(CONFLICT)?;
    String::from_utf16(value).map_err(|_| CONFLICT)
}

#[cfg(not(any(test, feature = "previews")))]
fn machine_path(view: u32) -> Result<Option<PathBuf>, &'static str> {
    use windows_sys::Win32::System::Registry::*;
    let mut key = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide(r"SOFTWARE\Valve\Steam").as_ptr(),
            0,
            KEY_QUERY_VALUE | view,
            &mut key,
        )
    };
    match status {
        2 => return Ok(None),
        0 => (),
        _ => return Err(CONFLICT),
    }
    let mut buffer = [0u16; 2048];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    let mut kind = 0;
    let code = unsafe {
        RegQueryValueExW(
            key,
            wide("InstallPath").as_ptr(),
            std::ptr::null(),
            &mut kind,
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    unsafe { RegCloseKey(key) };
    match code {
        2 => Ok(None),
        0 if kind == REG_SZ => Ok(Some(PathBuf::from(registry_string(&buffer, bytes)?))),
        _ => Err(CONFLICT),
    }
}

fn machine_conflict(
    managed: &Path,
    first_client: bool,
    views: [Result<Option<PathBuf>, &'static str>; 2],
) -> bool {
    views.into_iter().any(|view| match view {
        Ok(None) => false,
        Err(_) => true,
        // A machine-wide entry is never proof of ownership. Require the
        // existing DASH marker and both lexical and physical path identity.
        Ok(Some(path)) => {
            !first_client
                || !same(&path, managed)
                || !crate::install::is_local_folder(&path)
                || !matches!(
                    (fs::canonicalize(&path), fs::canonicalize(managed)),
                    (Ok(actual), Ok(expected)) if actual == expected
                )
        }
    })
}

#[cfg(not(any(test, feature = "previews")))]
fn system_install(managed: &Path, first_client: bool) -> bool {
    use windows_sys::Win32::System::Registry::*;
    if machine_conflict(
        managed,
        first_client,
        [KEY_WOW64_32KEY, KEY_WOW64_64KEY].map(machine_path),
    ) {
        return true;
    }
    ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(std::env::var_os)
        .any(|p| occupied(&PathBuf::from(p).join(r"Steam\steam.exe")))
}
// Read only client paths, never the active login name or remembered credentials.
// Unlike the discovery helper, treat inaccessible or malformed keys as occupied.
#[cfg(not(any(test, feature = "previews")))]
fn client_path(name: &str) -> Result<Option<PathBuf>, &'static str> {
    let path = client_string(name)?.map(|value| PathBuf::from(value.replace('/', "\\")));
    if path.as_ref().is_some_and(|p| !p.is_absolute()) {
        return Err(CONFLICT);
    }
    Ok(path)
}

#[cfg(not(any(test, feature = "previews")))]
pub(super) fn client_string(name: &str) -> Result<Option<String>, &'static str> {
    use windows_sys::Win32::System::Registry::*;
    let mut buffer = [0u16; 2048];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    match unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(r"Software\Valve\Steam").as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    } {
        2 | 3 => Ok(None),
        0 => registry_string(&buffer, bytes).map(Some),
        _ => Err(CONFLICT),
    }
}

// Steam may register one or both values. Neither a default directory nor
// a machine-wide install establishes which client belongs to this user.
pub(super) fn registration_paths() -> Option<(Option<PathBuf>, Option<PathBuf>)> {
    #[cfg(any(test, feature = "previews"))]
    {
        None
    }
    #[cfg(not(any(test, feature = "previews")))]
    {
        Some((
            client_path("SteamPath").ok()?,
            client_path("SteamExe").ok()?,
        ))
    }
}

pub(super) fn registered_root() -> Option<PathBuf> {
    let (path, exe) = registration_paths()?;
    registration(path, exe, &super::super::steam_runtime::managed_root())
}

// Migration must never claim a personal client, including a short-path alias.
// An unreadable registration is not evidence that the directory is free.
#[cfg(not(any(test, feature = "previews")))]
pub(crate) fn unregistered_runtime(root: &Path) -> bool {
    use windows_sys::Win32::System::Registry::{KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    separate_registrations(
        root,
        registration_paths(),
        [KEY_WOW64_32KEY, KEY_WOW64_64KEY].map(machine_path),
    )
}

#[cfg(test)]
pub(crate) fn unregistered_runtime(_: &Path) -> bool {
    false
}

fn separate_registrations(
    root: &Path,
    user: Option<(Option<PathBuf>, Option<PathBuf>)>,
    machine: [Result<Option<PathBuf>, &'static str>; 2],
) -> bool {
    let Some((dir, exe)) = user else { return false };
    let Ok(actual) = fs::canonicalize(root) else { return false };
    let separate = |path: &Path| {
        path.is_absolute()
            && !same(root, path)
            && fs::canonicalize(path).is_ok_and(|p| !same(&actual, &p))
    };
    dir.as_deref().is_none_or(separate)
        && exe.as_deref().is_none_or(|p| {
            p.file_name().is_some_and(|s| s.eq_ignore_ascii_case("steam.exe"))
                && p.parent().is_some_and(separate)
        })
        && machine.into_iter().all(|entry| {
            entry.is_ok_and(|path| path.as_deref().is_none_or(separate))
        })
}

fn registration(path: Option<PathBuf>, exe: Option<PathBuf>, managed: &Path) -> Option<PathBuf> {
    let root = registration_directory(path, exe, managed)?;
    let _file = publisher::open_executable(&root.join("steam.exe"))?;
    Some(root)
}

fn registration_directory(
    path: Option<PathBuf>,
    exe: Option<PathBuf>,
    managed: &Path,
) -> Option<PathBuf> {
    let root = path.or_else(|| Some(exe.as_deref()?.parent()?.to_path_buf()))?;
    let expected = root.join("steam.exe");
    if same(&root, managed)
        || exe
            .as_deref()
            .is_some_and(|p| p.to_string_lossy().ends_with(['/', '\\']) || !same(p, &expected))
    {
        return None;
    }
    // A drive-local short name can also resolve to the managed directory.
    match fs::symlink_metadata(managed) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Ok(_)
            if crate::install::is_local_folder(managed)
                && !same(
                    &fs::canonicalize(&root).ok()?,
                    &fs::canonicalize(managed).ok()?,
                ) =>
        {
            ()
        }
        _ => return None,
    }
    Some(root)
}

/// Keep the same signed file open for the entire handoff.
pub(super) fn verified_executable(exe: &Path) -> Option<fs::File> {
    publisher::open_executable(exe).filter(|file| publisher::is_valve(exe, file))
}

pub(super) fn verified_service(root: &Path) -> Option<(PathBuf, fs::File)> {
    let exe = root.join("bin").join("steamservice.exe");
    let file = publisher::open_service(&exe)?;
    publisher::is_valve(&exe, &file).then_some((exe, file))
}

fn valid_directory(path: &Path) -> bool {
    !occupied(path) || crate::install::is_local_folder(path)
}

fn valid_layout(root: &Path, local: &Path) -> bool {
    local.is_absolute()
        && valid_directory(root)
        && valid_directory(&local.join("Steam"))
        && [
            "config",
            "userdata",
            "appcache",
            "steamapps",
            "package",
            "logs",
        ]
        .iter()
        .all(|d| valid_directory(&root.join(d)))
}

fn absent_or_empty(dir: &Path) -> bool {
    !occupied(dir)
        || (crate::install::is_local_folder(dir)
            && fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none()))
}

fn clean_install_profile(root: &Path, local: &Path) -> bool {
    valid_layout(root, local)
        && !occupied(&local.join("Steam"))
        // Valve can ship defaults in config. Never open account files to
        // decide whether a profile exists, including the ConnectCache store.
        && [
            MARKER,
            FRESH,
            "config/loginusers.vdf",
            "config/config.vdf",
            "config/ConnectCache",
        ]
        .iter()
        .all(|path| !occupied(&root.join(path)))
        && ["userdata", "appcache", "logs", "steamapps"]
            .iter()
            .all(|dir| absent_or_empty(&root.join(dir)))
}

#[cfg(not(any(test, feature = "previews")))]
fn fresh_environment(root: &Path) -> bool {
    root == super::super::steam_runtime::managed_root()
        && clean_install_profile(root, &crate::library::local())
        && matches!(registration_paths(), Some((None, None)))
        && !system_install(root, false)
        && !launch_busy()
}

// Keep the same setup lock borrowed from before download until publication.
// A repair, partial installation or existing profile cannot acquire a ticket.
#[cfg(not(any(test, feature = "previews")))]
pub(crate) struct FreshInstall<'a> {
    root: &'a Path,
    _guard: &'a fs::File,
}

#[cfg(not(any(test, feature = "previews")))]
pub(crate) fn fresh_install<'a>(root: &'a Path, guard: &'a fs::File) -> Option<FreshInstall<'a>> {
    (absent_or_empty(root) && fresh_environment(root)).then_some(FreshInstall {
        root,
        _guard: guard,
    })
}

#[cfg(not(any(test, feature = "previews")))]
impl FreshInstall<'_> {
    pub(crate) fn finish(self) {
        if super::super::steam_runtime::is_installed(self.root) {
            publish_fresh(self.root, verified_executable, || fresh_environment(self.root));
        }
    }
}

// This optional receipt cannot change the installation result. Keep the
// verified EXE open through the final profile check and never replace a file.
fn publish_fresh(
    root: &Path,
    verify: impl FnOnce(&Path) -> Option<fs::File>,
    still_clean: impl FnOnce() -> bool,
) {
    use std::io::Write;
    let Some(_binary) = verify(&root.join("steam.exe")) else {
        return;
    };
    let Ok(mut file) = tempfile::NamedTempFile::new_in(root) else {
        return;
    };
    if file.write_all(FRESH_BYTES).is_ok() && still_clean() {
        let _ = file.persist_noclobber(root.join(FRESH));
    }
}

pub(crate) fn check_isolation() -> Result<(), &'static str> {
    #[cfg(not(any(test, feature = "previews")))]
    {
        let root = super::super::steam_runtime::managed_root();
        let local = crate::library::local();
        if !valid_layout(&root, &local) {
            return Err(CONFLICT);
        }
        // Coexistence policy: allow DASH's managed steam-runtime whenever no
        // external Steam client is actively running. We save/restore HKCU
        // keys and preserve unrelated VDF entries in local.vdf / config.
        let our_pid = live::installation()
            .and_then(|Installation(_, pin)| pin.map(|p| p.pid()))
            .unwrap_or(0);
        if other_writer(0, None, our_pid) != Some(false) {
            return Err(CONFLICT);
        }
    }
    Ok(())
}

// During shutdown the process handle lives in the plan, not SessionState.
// Only that handle may authorize excluding a writer from this check.
#[cfg(not(any(test, feature = "previews")))]
pub(super) fn check_shutdown(root: &Path, plan: &ShutdownPlan) -> Result<(), &'static str> {
    let pid = plan.shutdown_target(root, |pid| plan.cloud.owns_live(Some(pid)))?;
    if !valid_layout(root, &crate::library::local())
        || !plan.permitted(idle_epoch())
        || !desktop::on_dash_desktop(pid)
        || other_writer(0, None, pid) != Some(false)
        || number(ACTIVE, "pid") != pid
        || !plan.cloud.owns_live(Some(pid))
    {
        return Err(CONFLICT);
    }
    Ok(())
}

// Save and restore HKCU\Software\Valve\Steam values modified for a managed
// session so closing DASH leaves a coexisting system Steam untouched.
struct RegistryChange {
    name: &'static str,
    previous: Option<String>,
    applied: String,
}

#[cfg(not(any(test, feature = "previews")))]
static SAVED_REGISTRY: Mutex<Vec<RegistryChange>> = Mutex::new(Vec::new());

#[cfg(not(any(test, feature = "previews")))]
fn set_client_string(name: &str, value: Option<&str>) -> Result<(), &'static str> {
    use windows_sys::Win32::System::Registry::*;
    let mut key = std::ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide(r"Software\Valve\Steam").as_ptr(),
            0,
            std::ptr::null_mut(),
            0,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(CONFLICT);
    }
    let result = match value {
        Some(v) => {
            let encoded = wide(v);
            let bytes = (encoded.len() * 2) as u32;
            unsafe {
                RegSetValueExW(
                    key,
                    wide(name).as_ptr(),
                    0,
                    REG_SZ,
                    encoded.as_ptr().cast(),
                    bytes,
                )
            }
        }
        None => {
            let code = unsafe { RegDeleteValueW(key, wide(name).as_ptr()) };
            if code == 2 { 0 } else { code }
        }
    };
    unsafe { RegCloseKey(key) };
    if result == 0 { Ok(()) } else { Err(CONFLICT) }
}

#[cfg(not(any(test, feature = "previews")))]
pub(super) fn apply_managed_registry(root: &Path, account_name: &str) -> Result<(), &'static str> {
    let path_str = root.to_string_lossy().replace('\\', "/");
    let exe_str = root.join("steam.exe").to_string_lossy().replace('\\', "/");
    let mut saved = SAVED_REGISTRY.lock().map_err(|_| CONFLICT)?;
    for (name, value) in [
        ("SteamPath", path_str.as_str()),
        ("SteamExe", exe_str.as_str()),
        ("AutoLoginUser", account_name),
    ] {
        let previous = client_string(name)?;
        if previous.as_deref() != Some(value) {
            set_client_string(name, Some(value))?;
            saved.push(RegistryChange { name, previous, applied: value.to_owned() });
        }
    }
    Ok(())
}

fn restore_changes(
    saved: &mut Vec<RegistryChange>,
    read: impl Fn(&str) -> Result<Option<String>, &'static str>,
    mut write: impl FnMut(&str, Option<&str>) -> Result<(), &'static str>,
) {
    // Keep failed writes and all earlier changes to that same value for a
    // retry. If another client changed a value, discard its whole undo chain.
    let mut deferred = HashSet::new();
    let mut replaced = HashSet::new();
    for i in (0..saved.len()).rev() {
        let change = &saved[i];
        if deferred.contains(change.name) {
            continue;
        }
        if !replaced.contains(change.name) {
            let result = read(change.name).and_then(|current| {
                // Steam normalizes paths (case and separators) on shutdown.
                // Keep account selectors and unrelated strings exact.
                let ours = current.as_deref().is_some_and(|value| {
                    value == change.applied
                        || (matches!(change.name, "SteamPath" | "SteamExe")
                            && Path::new(value).is_absolute()
                            && (change.name != "SteamExe" || !value.ends_with(['/', '\\']))
                            && same(Path::new(value), Path::new(&change.applied)))
                });
                if ours {
                    write(change.name, change.previous.as_deref())
                } else {
                    replaced.insert(change.name);
                    Ok(())
                }
            });
            if result.is_err() {
                deferred.insert(change.name);
                continue;
            }
        }
        saved.remove(i);
    }
}

#[cfg(not(any(test, feature = "previews")))]
fn try_restore() -> bool {
    let Ok(mut saved) = SAVED_REGISTRY.lock() else { return false };
    if !saved.is_empty() && other_writer(0, None, 0) == Some(false) {
        restore_changes(&mut saved, client_string, set_client_string);
    }
    saved.is_empty()
}

pub(super) fn restore_managed_registry() {
    #[cfg(not(any(test, feature = "previews")))]
    let _ = try_restore();
}

pub(super) fn restore_on_exit() {
    #[cfg(not(any(test, feature = "previews")))]
    for attempt in 0..=5 {
        if attempt != 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
        if try_restore() {
            break;
        }
    }
}

// Called only after Steam has an unambiguous remembered owner in this
// installation. Never claim pre-existing Windows data as a fresh profile.
pub(super) fn prepare_profile(root: &Path) -> Result<(), &'static str> {
    check_isolation()?;
    if marker(root) {
        return Ok(());
    }
    if !super::super::steam_runtime::is_managed_root(root) || !crate::install::is_local_folder(root)
    {
        return Err(CONFLICT);
    }
    // Keep first-install evidence conditional on registration. Resuming a
    // remembered login must never promote it to a legacy client marker.
    if read_marker(root, FRESH, FRESH_BYTES) {
        return Ok(());
    }
    crate::install::write_metadata(&root.join(MARKER), b"fresh-client").map_err(|_| CONFLICT)?;
    check_isolation()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_recognizes_valve_normalized_paths_and_respects_new_values() {
        let saved_path = |name, applied: &str| RegistryChange {
            name,
            previous: Some("personal".into()),
            applied: applied.to_owned(),
        };
        let mut saved = vec![
            saved_path("SteamExe", "C:/Local/DASH/steam.exe"),
            saved_path("SteamPath", "C:/Local/DASH"),
            saved_path("AutoLoginUser", "Player"),
        ];
        let mut restored = Vec::new();
        restore_changes(
            &mut saved,
            |name| Ok(Some(match name {
                "SteamPath" => r"c:\local\dash\",
                "SteamExe" => "c:/local/other/steam.exe",
                _ => "player",
            }.to_owned())),
            |name, value| {
                restored.push((name.to_owned(), value.map(str::to_owned)));
                Ok(())
            },
        );
        assert!(saved.is_empty());
        assert_eq!(restored, [("SteamPath".to_owned(), Some("personal".to_owned()))]);
    }

    #[test]
    fn rollback_removes_only_the_normalized_executable_that_dash_supplied() {
        for (observed, expected) in [(r"c:\local\dash\steam.exe", 1), ("c:/local/dash/steam.exe/", 0)] {
            let mut saved = vec![RegistryChange {
                name: "SteamExe",
                previous: None,
                applied: "C:/Local/DASH/steam.exe".into(),
            }];
            let mut removed = 0;
            restore_changes(&mut saved, |_| Ok(Some(observed.into())), |name, value| {
                assert_eq!(name, "SteamExe");
                assert!(value.is_none());
                removed += 1;
                Ok(())
            });
            assert_eq!(removed, expected);
        }
    }

    #[test]
    fn rollback_restores_only_successful_unchanged_writes() {
        let change = |name, previous| RegistryChange { name, previous, applied: "managed".into() };
        let mut saved = vec![
            change("first", Some("old".into())),
            change("new", None),
            change("replaced", None),
            change("unreadable", None),
        ];
        let mut writes = Vec::new();
        restore_changes(&mut saved, |name| match name {
            "replaced" => Ok(Some("external".into())),
            "unreadable" => Err(CONFLICT),
            _ => Ok(Some("managed".into())),
        }, |name, value| {
            writes.push((name.to_owned(), value.map(str::to_owned)));
            Ok(())
        });
        assert_eq!(writes, vec![("new".to_owned(), None), ("first".to_owned(), Some("old".into()))]);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].name, "unreadable");
        restore_changes(&mut saved, |_| Ok(Some("managed".into())), |_, _| Err(CONFLICT));
        assert_eq!(saved.len(), 1);
        restore_changes(&mut saved, |_| Ok(Some("managed".into())), |_, _| Ok(()));
        assert!(saved.is_empty());
    }

    #[test]
    fn migration_requires_distinct_user_and_machine_registrations() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("steam-runtime");
        let other = temp.path().join("Steam");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&other).unwrap();
        let empty = || [Ok(None), Ok(None)];
        let user = || Some((Some(other.clone()), Some(other.join("steam.exe"))));
        assert!(separate_registrations(&root, user(), [Ok(Some(other.clone())), Ok(None)]));
        assert!(!separate_registrations(&root, None, empty()));
        assert!(!separate_registrations(&root, Some((Some(root.clone()), None)), empty()));
        assert!(!separate_registrations(&root, Some((None, Some(root.join("steam.exe")))), empty()));
        for i in 0..2 {
            let mut views = empty();
            views[i] = Ok(Some(other.join("../steam-runtime")));
            assert!(!separate_registrations(&root, user(), views));
            let mut views = empty();
            views[i] = Err(CONFLICT);
            assert!(!separate_registrations(&root, user(), views));
        }
    }

    #[test]
    fn fresh_install_requires_steam_to_register_the_exact_copy() {
        let temp = tempfile::tempdir().unwrap();
        let local = temp.path();
        let root = local.join("managed");
        let exe = root.join("steam.exe");
        assert!(absent_or_empty(&root));
        fs::create_dir(&root).unwrap();
        assert!(absent_or_empty(&root));
        fs::create_dir(root.join("config")).unwrap();
        assert!(clean_install_profile(&root, local));
        fs::write(root.join("config/defaults.vdf"), b"defaults").unwrap();
        fs::write(&exe, b"fixture").unwrap();
        assert!(!absent_or_empty(&root));
        publish_fresh(
            &root,
            |p| fs::File::open(p).ok(),
            || clean_install_profile(&root, local),
        );
        assert!(!marker(&root));
        assert!(!clean_install_profile(&root, local));

        fs::create_dir(local.join("Steam")).unwrap();
        let own = |dir: Option<&Path>, image: Option<&Path>| registered_fresh(&root, dir, image);
        assert!(!own(None, None));
        assert!(conflict(&root, None, false, true, own(None, None)));
        assert!(own(Some(&root), None));
        assert!(own(None, Some(&exe)));
        assert!(own(Some(&root), Some(&exe)));
        assert!(!own(Some(local), Some(&exe)));
        assert!(!own(Some(&root), Some(&local.join("steam.exe"))));
        assert!(!own(Some(&root.join("../managed")), None));
        fs::hard_link(root.join(FRESH), local.join("alias")).unwrap();
        assert!(!own(Some(&root), Some(&exe)));
    }

    #[test]
    fn fresh_install_skips_existing_or_late_profile_data() {
        for path in [
            "Steam",
            "managed/config/loginusers.vdf",
            "managed/config/config.vdf",
            "managed/config/ConnectCache",
            "managed/userdata/saved",
            "managed/logs/previous",
        ] {
            let temp = tempfile::tempdir().unwrap();
            let local = temp.path();
            let root = local.join("managed");
            fs::create_dir(&root).unwrap();
            assert!(clean_install_profile(&root, local));
            let exe = root.join("steam.exe");
            fs::write(&exe, b"fixture").unwrap();
            publish_fresh(
                &root,
                |p| {
                    let entry = local.join(path);
                    fs::create_dir_all(entry.parent().unwrap()).unwrap();
                    if path == "Steam" {
                        fs::create_dir(entry).unwrap();
                    } else {
                        fs::write(entry, b"fixture").unwrap();
                    }
                    fs::File::open(p).ok()
                },
                || clean_install_profile(&root, local),
            );
            assert!(!clean_install_profile(&root, local), "{path}");
            assert!(!root.join(FRESH).exists(), "{path}");
            assert_eq!(fs::read(&exe).unwrap(), b"fixture");
        }
    }

    #[test]
    fn fresh_install_rejects_unverified_exe_and_never_replaces_a_receipt() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let exe = root.join("steam.exe");
        let receipt = root.join(FRESH);
        fs::write(&exe, b"fixture").unwrap();
        publish_fresh(root, |_| None, || true);
        assert!(!receipt.exists());
        fs::write(&receipt, b"keep").unwrap();
        publish_fresh(root, |p| fs::File::open(p).ok(), || true);
        assert_eq!(fs::read(&receipt).unwrap(), b"keep");
        assert_eq!(fs::read(&exe).unwrap(), b"fixture");
    }

    #[test]
    fn machine_registration_requires_an_existing_marked_dash_root_in_both_views() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("managed");
        let personal = temp.path().join("personal");
        let own = || Ok(Some(root.clone()));
        let foreign = || Ok(Some(personal.clone()));
        let blocked = |views| machine_conflict(&root, marker(&root), views);
        assert!(!blocked([Ok(None), Ok(None)]));
        assert!(blocked([own(), Ok(None)]));
        fs::create_dir(&root).unwrap();
        fs::create_dir(&personal).unwrap();
        assert!(blocked([own(), own()]));
        fs::write(root.join(MARKER), b"wrong-client").unwrap();
        assert!(blocked([own(), own()]));
        fs::write(root.join(MARKER), b"fresh-client").unwrap();
        assert!(!blocked([own(), Ok(None)]));
        assert!(!blocked([Ok(None), own()]));
        assert!(!blocked([own(), own()]));
        assert!(blocked([own(), foreign()]));
        assert!(blocked([foreign(), own()]));
        assert!(blocked([Err(CONFLICT), own()]));
        assert!(blocked([own(), Err(CONFLICT)]));
        assert!(blocked([own(), Ok(Some(root.join("../managed")))]));
        assert!(blocked([own(), Ok(Some(PathBuf::from("managed")))]));
        fs::hard_link(root.join(MARKER), temp.path().join("alias")).unwrap();
        assert!(blocked([own(), own()]));
    }

    #[test]
    fn managed_layout_never_accepts_a_file_in_place_of_a_directory() {
        let temp = tempfile::tempdir().unwrap();
        let local = temp.path();
        let root = local.join("runtime");
        fs::create_dir(&root).unwrap();
        assert!(valid_layout(&root, local));
        assert!(!valid_layout(&root, Path::new("relative")));
        for sub in [
            "config",
            "userdata",
            "appcache",
            "steamapps",
            "package",
            "logs",
        ] {
            let path = root.join(sub);
            fs::write(&path, "changed").unwrap();
            assert!(!valid_layout(&root, local));
            fs::remove_file(&path).unwrap();
        }
        fs::write(local.join("Steam"), "changed").unwrap();
        assert!(!valid_layout(&root, local));
    }

    #[test]
    fn machine_registry_string_rejects_malformed_and_ambiguous_values() {
        let raw = [65, 66, 0];
        assert_eq!(registry_string(&raw, 6).as_deref(), Ok("AB"));
        for bytes in [0, 4, 5, 8] {
            assert!(registry_string(&raw, bytes).is_err());
        }
        assert!(registry_string(&[65, 0, 66, 0], 8).is_err());
        assert!(registry_string(&[0xd800, 0], 4).is_err());
    }

    #[test]
    fn an_updating_client_does_not_authorize_an_absent_or_mismatched_registration() {
        let temp = tempfile::tempdir().unwrap();
        let managed = temp.path().join("managed");
        let root = temp.path().join("client");
        let exe = root.join("steam.exe");
        fs::create_dir_all(root.join("package/tmp")).unwrap();
        fs::write(&exe, b"old").unwrap();
        fs::write(root.join("package/client.zip.vz.123"), b"new").unwrap();
        assert_eq!(registration(Some(root.clone()), Some(exe.clone()), &managed), Some(root.clone()));
        assert!(registration(None, None, &managed).is_none());
        assert!(registration(Some(root.clone()), Some(root.join("other.exe")), &managed).is_none());
        assert!(registration(Some(root), Some(managed.join("steam.exe")), &managed).is_none());
    }

    #[test]
    fn registration_requires_one_consistent_local_client_and_never_uses_defaults() {
        assert!(registered_root().is_none());
        let temp = tempfile::tempdir().unwrap();
        let managed = temp.path().join("managed");
        let root = temp.path().join("client");
        fs::create_dir(&managed).unwrap();
        fs::create_dir(&root).unwrap();
        let exe = root.join("steam.exe");
        let resolve = |path: Option<&Path>, file: Option<&Path>| {
            registration(
                path.map(Path::to_path_buf),
                file.map(Path::to_path_buf),
                &managed,
            )
        };
        assert!(resolve(None, None).is_none());
        assert!(resolve(Some(&root), None).is_none());
        fs::write(&exe, b"placeholder").unwrap();
        fs::write(managed.join("steam.exe"), b"managed").unwrap();
        assert_eq!(resolve(Some(&root), None).as_ref(), Some(&root));
        assert_eq!(resolve(None, Some(&exe)).as_ref(), Some(&root));
        assert_eq!(resolve(Some(&root), Some(&exe)).as_ref(), Some(&root));
        assert!(resolve(Some(&managed), None).is_none());
        assert!(resolve(Some(&root), Some(&managed.join("steam.exe"))).is_none());
        assert!(resolve(Some(&root), Some(&root.join("other.exe"))).is_none());
        assert!(resolve(None, Some(Path::new("steam.exe"))).is_none());
        assert!(resolve(Some(&root.join("../client")), None).is_none());
    }

    #[test]
    fn a_locked_missing_or_replaced_image_cannot_authorize_a_borrowed_client() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("client");
        let managed = temp.path().join("managed");
        fs::create_dir_all(root.join("package/tmp")).unwrap();
        fs::create_dir(root.join("logs")).unwrap();
        let exe = root.join("steam.exe");
        fs::write(&exe, b"old").unwrap();
        let registered = || registration(Some(root.clone()), Some(exe.clone()), &managed);
        assert_eq!(registered(), Some(root.clone()));
        let lock = fs::OpenOptions::new()
            .write(true)
            .share_mode(0)
            .open(&exe)
            .unwrap();
        assert!(registered().is_none());
        fs::write(root.join("package/client.zip.vz.123"), b"new").unwrap();
        assert!(registered().is_none());
        drop(lock);
        fs::remove_file(&exe).unwrap();
        assert!(registered().is_none());
        fs::write(&exe, b"replacement").unwrap();
        assert_eq!(registered(), Some(root.clone()));
        assert!(verified_executable(&exe).is_none());
    }

    #[test]
    fn service_requires_an_independent_signed_binary_in_bin() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        let exe = bin.join("steamservice.exe");
        assert!(verified_service(root).is_none());
        fs::write(&exe, b"MZ Valve Corp.").unwrap();
        assert!(publisher::open_service(&exe).is_some());
        assert!(publisher::open_executable(&exe).is_none());
        assert!(verified_service(root).is_none());
        fs::hard_link(&exe, root.join("alias.exe")).unwrap();
        assert!(publisher::open_service(&exe).is_none());
    }

    #[test]
    #[ignore = "DASH_RUNTIME_STEAM_EXE points to a complete local runtime, read-only"]
    fn managed_service_accepts_signed_runtime_binary_without_elevation() {
        let exe = PathBuf::from(std::env::var_os("DASH_RUNTIME_STEAM_EXE").unwrap());
        let root = exe.parent().unwrap();
        let (service, pinned) = verified_service(root).expect("expected the signed Valve service");
        assert_eq!(service, root.join("bin").join("steamservice.exe"));
        assert!(pinned.metadata().unwrap().len() > 0);
    }

    #[test]
    fn unsigned_or_linked_files_are_not_accepted_as_steam() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let exe = root.join("steam.exe");
        let managed = root.join("managed");
        fs::write(&exe, b"MZ Valve Corp.").unwrap();
        assert!(verified_executable(&exe).is_none());
        fs::hard_link(&exe, root.join("alias.exe")).unwrap();
        assert!(registration(Some(root.to_owned()), None, &managed).is_none());
        assert!(verified_executable(&exe).is_none());
    }

    #[test]
    fn redirected_registration_is_not_a_local_client() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let client = root.join("client");
        let redirect = root.join("redirect");
        fs::create_dir(&client).unwrap();
        fs::write(client.join("steam.exe"), b"placeholder").unwrap();
        if let Err(e) = std::os::windows::fs::symlink_dir(&client, &redirect) {
            if e.raw_os_error() == Some(1314) {
                return; // Windows symlink creation requires a privilege on some hosts.
            }
            panic!("{e}");
        }
        assert!(registration(Some(redirect), None, &root.join("managed")).is_none());
    }

    #[test]
    fn personal_registration_or_unattributed_client_data_stop_bootstrap() {
        let root = Path::new(r"C:\DashLauncher\steam-runtime");
        let own = Some(Path::new("c:/DashLauncher/steam-runtime/"));
        assert!(!conflict(root, None, false, false, false));
        assert!(conflict(root, None, false, true, false));
        assert!(conflict(
            root,
            Some(Path::new(r"D:\Steam")),
            false,
            false,
            true
        ));
        assert!(conflict(root, own, true, true, true));
        assert!(conflict(root, own, false, true, false));
        assert!(!conflict(root, own, false, true, true));
    }
}
