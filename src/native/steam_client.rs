//! Bind each launch to a single Steam installation and licensed account.
//! Never modify the registered installation or close an existing user session.
use super::number;
use std::{
    collections::HashSet,
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
#[cfg(not(any(test, feature = "previews")))]
use {super::wide, std::ffi::c_void};

mod desktop;
mod isolation;
mod managed_cloud;
mod remembered;
mod quiet;

pub(crate) const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);

static CLOSE_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn idle_epoch() -> u64 {
    CLOSE_EPOCH.load(std::sync::atomic::Ordering::SeqCst)
}

pub(crate) fn cancel_idle_close() {
    CLOSE_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}
mod live;
mod sso;
mod startup;
mod updater;
pub(crate) use isolation::check_isolation;
#[cfg(any(test, not(feature = "previews")))]
pub(crate) use isolation::unregistered_runtime;
#[cfg(not(any(test, feature = "previews")))]
pub(crate) use isolation::fresh_install;
#[cfg(not(any(test, feature = "previews")))]
pub(crate) use sso::install_steam_service;
pub(crate) use sso::steam_service_installed;

pub(crate) fn register_library_folder(root: &Path, game_dir: &Path) {
    if !super::steam_runtime::is_managed_root(root) {
        return;
    }
    let Ok(_guard) = super::steam_runtime::try_setup_lock(root) else { return };
    if super::steam_runtime::owns_installation(root) && !runtime_busy(root) {
        try_register_library(root, game_dir);
    }
}

// Failure to update the optional index must not block a verified direct
// launch. Both registration paths retry on a subsequent cold start.
fn try_register_library(root: &Path, game_dir: &Path) {
    if let Err(_message) = sso::ensure_library_folder(root, game_dir) {
        #[cfg(not(any(test, feature = "previews")))]
        super::log(_message);
    }
}

#[derive(Clone)]
#[cfg_attr(any(test, feature = "previews"), allow(dead_code))]
pub(crate) struct SsoCredentials {
    pub(crate) account_name: String,
    pub(crate) refresh_token: zeroize::Zeroizing<String>,
}

static SSO_CREDENTIAL: OnceLock<Mutex<std::collections::HashMap<u64, SsoCredentials>>> =
    OnceLock::new();

fn sso_map() -> &'static Mutex<std::collections::HashMap<u64, SsoCredentials>> {
    SSO_CREDENTIAL.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Stage the active DASH Steam account's credentials in memory for managed
/// `steam-runtime` launches without ever logging or persisting raw tokens.
/// Keyed by SteamID64 so multiple linked accounts never overwrite each other.
pub(crate) fn set_sso_credentials(owner: u64, account_name: String, refresh_token: String) {
    if !dash_cm::is_person(owner)
        || account_name.trim().is_empty()
        || refresh_token.trim().is_empty()
    {
        return;
    }
    if let Ok(mut slot) = sso_map().lock() {
        slot.insert(
            owner,
            SsoCredentials {
                account_name,
                refresh_token: zeroize::Zeroizing::new(refresh_token),
            },
        );
    }
}

pub(crate) fn clear_sso_credentials(owner: Option<u64>) {
    // Resetting an empty account slot (e.g. while adding another account)
    // has no owner and must not sign out the other connected profiles.
    if let Some(id) = owner {
        if let Ok(mut slot) = sso_map().lock() {
            slot.remove(&id);
        }
    }
}

#[cfg(not(any(test, feature = "previews")))]
fn load_sso_credentials(owner: u64) -> Option<SsoCredentials> {
    sso_map()
        .lock()
        .ok()
        .and_then(|slot| slot.get(&owner).cloned())
}

#[cfg(test)]
const DEADLOCK: u32 = 1_422_450;
pub(crate) const TIMEOUT: &str = "Встроенный Steam не успел подключиться. Повторите запуск игры.";
const WRONG_USER: &str = "Активный аккаунт Steam не совпадает с владельцем игры.";
const UNAVAILABLE: &str = "Модуль Steam недоступен. Установите его в настройках DASH.";
const EXTERNAL: &str = "Не удалось дождаться готовности Steam. Повторите запуск игры.";
pub(crate) const LOGIN_REQUIRED: &str = "Не удалось подготовить сохранённый вход владельца игры. Проверьте подключение аккаунта в DASH.";
pub(crate) const LOGIN_REJECTED: &str =
    "Steam не смог продолжить сохранённый вход. Аккаунт в DASH по-прежнему подключён.";
pub(crate) const LOGIN_DELAYED: &str = "Steam не завершил вход вовремя. Повторите запуск игры.";
pub(crate) const UPDATE_DELAYED: &str =
    "Обновление Steam заняло больше времени, чем ожидалось. Повторите запуск игры позже.";
const FAILED: &str = "Не удалось передать запуск игры в Steam. Проверьте клиент.";
const CHANGED: &str = "Клиент Steam перезапущен или закрыт. Повторите запуск.";
const CACHE_BUSY: &str = "Модуль Steam занят. Повторите очистку после завершения его работы.";
const CACHE_FAILED: &str = "Не удалось очистить кеш Steam. Проверьте доступ к папке клиента.";
const ACTIVE: &str = r"Software\Valve\Steam\ActiveProcess";

#[cfg(not(any(test, feature = "previews")))]
const HIDDEN_DESKTOP_NAME: &str = "DASH_Steam_Hidden";
const HIDDEN_DESKTOP_PATH: &str = r"WinSta0\DASH_Steam_Hidden";
#[cfg(not(any(test, feature = "previews")))]
const DESKTOP_ACCESS: u32 = 0x000F_01FF;
const FREEZE_DELAY_DEFAULT: Duration = Duration::from_secs(20);
const REPARSE_POINT: u32 = 0x400;

/// Scoped to new processes. An already-running Steam does not inherit these
/// when its IPC relay runs, and may still draw its own overlay.
pub(crate) const NO_OVERLAY_ENV: &[(&str, &str)] = &[
    ("SteamNoOverlayUI", "1"),
    ("SteamNoOverlayUIDrawing", "1"),
    ("DISABLE_VK_LAYER_VALVE_steam_overlay_1", "1"),
    ("ENABLE_VK_LAYER_VALVE_steam_overlay_1", "0"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadyState {
    Waiting,
    Updating,
    LoadingLibrary,
    Ready,
}

/// Active flags for modern Steam clients after Valve removed `-no-browser`.
pub(crate) const MINIMAL_START_ARGS: &[&str] = &[
    "-silent",
    "-quicklogin",
    "-cef-force-occlusion",
    "-cef-disable-gpu",
    "-vrdisable",
    "-nofriendsui",
    "-nochatui",
];

#[cfg(not(any(test, feature = "previews")))]
#[link(name = "user32")]
extern "system" {
    fn CreateDesktopW(
        lpsz_desktop: *const u16,
        lpsz_device: *const u16,
        p_devmode: *const c_void,
        dw_flags: u32,
        dw_desired_access: u32,
        lpsa: *const c_void,
    ) -> isize;
    fn CloseDesktop(h_desktop: isize) -> i32;
}

#[cfg(not(any(test, feature = "previews")))]
#[link(name = "kernel32")]
extern "system" {
    fn SetProcessWorkingSetSizeEx(
        h_process: *mut c_void,
        dw_minimum_working_set_size: usize,
        dw_maximum_working_set_size: usize,
        flags: u32,
    ) -> i32;
}

pub(crate) fn freeze_delay() -> Duration {
    FREEZE_DELAY_DEFAULT
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
enum State {
    Closed,
    Connecting,
    Ready,
    DifferentUser,
}

fn state(live: bool, active: u32, owner: u64) -> State {
    if !live {
        State::Closed
    } else if active == 0 || active == u32::MAX {
        State::Connecting
    } else if active == owner as u32 {
        State::Ready
    } else {
        State::DifferentUser
    }
}

// ActiveUser can change while we inspect the image path. Allow a stable
// process to finish signing in, but never trust a sample across a PID change.
fn sampled_state(
    owner: u64,
    before: (u32, u32),
    after: (u32, u32),
) -> Result<State, &'static str> {
    if before.0 != after.0 {
        return Err(CHANGED);
    }
    if before.1 != after.1 {
        return Ok(State::Connecting);
    }
    Ok(state(true, after.1, owner))
}

fn image_for_handle(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<String> {
    use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;
    let mut path = [0u16; 2048];
    let mut len = path.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| String::from_utf16_lossy(&path[..len as usize]))
}

pub(super) fn process_image_path(pid: u32) -> Option<String> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let image = image_for_handle(handle);
        CloseHandle(handle);
        image
    }
}

fn running(pid: u32, exe: &Path) -> bool {
    let expected = exe.to_string_lossy().replace('/', "\\").to_lowercase();
    process_image_path(pid).is_some_and(|p| p.to_lowercase() == expected)
}

// A failed process-path query is not proof of shutdown. A restricted
// steam.exe, another installation or an incomplete process snapshot must
// keep the external writer lock. No client is opened by this probe.
fn writer_in_snapshot(pid: u32, only_root: Option<&Path>) -> Option<bool> {
    other_writer(pid, only_root, 0)
}

fn writer_may_use_root(root: &Path, image: Option<&Path>) -> bool {
    use super::activity_index::normalized;
    let Some(directory) = image.and_then(Path::parent).and_then(normalized) else {
        return true;
    };
    normalized(root).is_none_or(|target| target == directory)
}

fn other_writer(pid: u32, only_root: Option<&Path>, exclude: u32) -> Option<bool> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::*,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut found = None;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&n| n == 0)
                    .unwrap_or(entry.szExeFile.len());
                if entry.th32ProcessID != exclude && ((pid != 0 && entry.th32ProcessID == pid)
                    || ["steam.exe", "steamcmd.exe"].iter().any(|name| {
                        name.len() == len
                            && entry.szExeFile[..len]
                                .iter()
                                .zip(name.bytes())
                                .all(|(&c, b)| {
                                    u8::try_from(c).is_ok_and(|v| v.eq_ignore_ascii_case(&b))
                                })
                    }))
                {
                    let may_use_root = only_root.is_none_or(|root| {
                        let image = process_image_path(entry.th32ProcessID);
                        writer_may_use_root(root, image.as_deref().map(Path::new))
                    });
                    if may_use_root {
                        found = Some(true);
                        break;
                    }
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    if GetLastError() == ERROR_NO_MORE_FILES {
                        found = Some(false);
                    }
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

fn may_write(before: u32, after: u32, snapshot: Option<bool>) -> bool {
    before != after || snapshot != Some(false)
}

// Package preparation and cache cleanup touch only the private runtime. The stricter
// all-client exclusion still applies to starting Steam.
pub(crate) fn runtime_busy(root: &Path) -> bool {
    !super::steam_runtime::is_managed_root(root) || writer_in_snapshot(0, Some(root)) != Some(false)
}

// The library may have been scanned before the embedded client started.
// Always read progress from the instance actually serving this session.
#[cfg(not(any(test, feature = "previews")))]
pub(crate) fn download_log_root() -> Option<PathBuf> {
    let pid = number(ACTIVE, "pid");
    let root = super::steam_runtime::managed_root();
    (pid != 0 && running(pid, &root.join("steam.exe")) && number(ACTIVE, "pid") == pid)
        .then_some(root)
}

pub(crate) fn downloads_may_run(root: &Path) -> bool {
    let pid = number(ACTIVE, "pid");
    if running(pid, &root.join("steam.exe")) {
        return true;
    }
    let snapshot = writer_in_snapshot(pid, None);
    may_write(pid, number(ACTIVE, "pid"), snapshot)
}

// Windows can reuse the last Steam PID for an unrelated process. Ignore
// it only after identifying that process and checking again for Steam.
#[cfg(any(test, not(feature = "previews")))]
fn game_writer_candidate(
    pid: u32,
    snapshot: impl Fn(u32) -> Option<bool>,
    image: impl FnOnce(u32) -> Option<String>,
    current: impl FnOnce() -> u32,
) -> Option<u32> {
    if !snapshot(pid)? {
        return (current() == pid).then_some(0);
    }
    let path = PathBuf::from(image(pid)?);
    if pid == 0 || !path.is_absolute() {
        return None;
    }
    let name = path.file_name()?;
    if name.eq_ignore_ascii_case("steam.exe") {
        return Some(pid);
    }
    if name.eq_ignore_ascii_case("steamcmd.exe") || snapshot(0)? {
        return None;
    }
    (current() == pid).then_some(0)
}

// For game files only. Zero means no Steam writer, None means we could
// not identify one stable client or it is using this specific game.
#[cfg(any(test, not(feature = "previews")))]
pub(crate) fn game_writer(app: u32) -> Option<u32> {
    let pid = game_writer_candidate(
        number(ACTIVE, "pid"),
        |pid| writer_in_snapshot(pid, None),
        process_image_path,
        || number(ACTIVE, "pid"),
    )?;
    if pid == 0 {
        return Some(0);
    }
    let key = format!(r"Software\Valve\Steam\Apps\{app}");
    if other_writer(0, None, pid)?
        || number(r"Software\Valve\Steam", "RunningAppID") == app
        || !quiet::explicitly_zero(&key, "Running")
        || !quiet::explicitly_zero(&key, "Updating")
        || number(ACTIVE, "pid") != pid
    {
        return None;
    }
    Some(pid)
}

// Windows may have recycled a closed Steam client's ActiveProcess PID.
// For launch, count all steam.exe and steamcmd.exe entries, even if Windows
// denies access to their paths. File writes also check the registered image.
fn launch_busy() -> bool {
    let before = number(ACTIVE, "pid");
    let clients = writer_in_snapshot(0, None);
    may_write(before, number(ACTIVE, "pid"), clients)
}

fn quote_win_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '"')) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut slashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            slashes += 1;
        } else if ch == '"' {
            for _ in 0..(slashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            slashes = 0;
        } else {
            for _ in 0..slashes {
                out.push('\\');
            }
            slashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(slashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

// Hold the kernel handle returned by CreateProcessW. A PID can be reused
// after the updater restarts the client, so never reopen it to claim ownership.
struct Spawned {
    pid: u32,
    handle: std::os::windows::io::OwnedHandle,
}

impl Spawned {
    fn alive(&self) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::WAIT_TIMEOUT, System::Threading::WaitForSingleObject};
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
}

#[cfg(not(any(test, feature = "previews")))]
fn spawn_steam_on_desktop(
    exe: &Path,
    cwd: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
    shutdown: Option<&ShutdownPlan>,
) -> Result<Spawned, &'static str> {
    use std::os::windows::io::FromRawHandle;
    if exe != cwd.join("steam.exe") || !super::steam_runtime::owns_installation(cwd) {
        return Err(CHANGED);
    }
    match shutdown {
        Some(plan) if args == ["-shutdown"] => isolation::check_shutdown(cwd, plan)?,
        Some(_) => return Err(CHANGED),
        None => check_isolation()?,
    }
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            CreateProcessW, PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTUPINFOW,
        },
        UI::WindowsAndMessaging::SW_HIDE,
    };
    const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
    let mut cmd_line = quote_win_arg(&exe.to_string_lossy());
    for arg in args {
        cmd_line.push(' ');
        cmd_line.push_str(&quote_win_arg(arg));
    }
    let exe_w = wide(exe);
    let cwd_w = wide(cwd);
    let desk_w = wide(HIDDEN_DESKTOP_PATH);
    let mut cmd_w = wide(&cmd_line);
    let mut overrides = vec![("__COMPAT_LAYER", "RUNASINVOKER")];
    overrides.extend_from_slice(extra_env);
    let env_block = unicode_env_block(&overrides);
    unsafe {
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        si.lpDesktop = desk_w.as_ptr().cast_mut();
        si.dwFlags = STARTF_USESHOWWINDOW;
        si.wShowWindow = SW_HIDE as u16;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let ok = CreateProcessW(
            exe_w.as_ptr(),
            cmd_w.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_UNICODE_ENVIRONMENT,
            env_block.as_ptr().cast(),
            cwd_w.as_ptr(),
            &si,
            &mut pi,
        );
        if ok == 0 {
            return Err(FAILED);
        }
        let pid = pi.dwProcessId;
        if !pi.hThread.is_null() {
            CloseHandle(pi.hThread);
        }
        // Successful CreateProcessW transfers ownership of hProcess to us.
        Ok(Spawned { pid, handle: std::os::windows::io::OwnedHandle::from_raw_handle(pi.hProcess) })
    }
}

#[cfg(not(any(test, feature = "previews")))]
fn unicode_env_block(overrides: &[(&str, &str)]) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut entries: Vec<(String, String)> = std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    for &(k, v) in overrides {
        entries.retain(|(ek, _)| !ek.eq_ignore_ascii_case(k));
        entries.push((k.to_owned(), v.to_owned()));
    }
    entries.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    let mut out = Vec::new();
    for (k, v) in entries {
        out.extend(std::ffi::OsStr::new(&format!("{k}={v}")).encode_wide());
        out.push(0);
    }
    out.push(0);
    out
}

#[cfg(any(test, feature = "previews"))]
fn spawn_steam_on_desktop(
    _exe: &Path,
    _cwd: &Path,
    _args: &[&str],
    _extra_env: &[(&str, &str)],
    _shutdown: Option<&ShutdownPlan>,
) -> Result<Spawned, &'static str> {
    Err(FAILED)
}

#[cfg(not(any(test, feature = "previews")))]
#[derive(Debug, PartialEq, Eq)]
struct DesktopHandle(isize);

#[cfg(not(any(test, feature = "previews")))]
unsafe impl Send for DesktopHandle {}

#[derive(Default)]
struct ShutdownPlan {
    generation: u64,
    idle_epoch: Option<u64>,
    resume_pids: Vec<u32>,
    resume_root: Option<PathBuf>,
    shutdown_root: Option<PathBuf>,
    shutdown_hidden: bool,
    spawned_pid: Option<u32>,
    cloud: managed_cloud::Ledger,
    close_desktop: bool,
}

#[derive(Default)]
struct SessionState {
    // A game can be relaunched before its previous watcher has completed.
    active_games: HashSet<u64>,
    owned_by_dash: bool,
    hidden_desktop: bool,
    spawned_pid: Option<u32>,
    steam_root: Option<PathBuf>,
    frozen_pids: Vec<u32>,
    session_gen: u64,
    // The game generation also advances on an idle return. The child
    // generation survives that return until Steam is actually replaced.
    child_gen: u64,
    retiring: bool,
    cloud: managed_cloud::Ledger,
}

impl SessionState {
    fn spawned(&mut self, root: &Path, pid: u32) {
        // A previous child can disappear while its last watcher is waiting
        // for Cloud. Neither its serial nor its proof may retire this child.
        self.retiring = false;
        self.child_gen = self.child_gen.wrapping_add(1);
        self.cloud = managed_cloud::Ledger::replaced(!self.active_games.is_empty());
        self.session_gen = self.session_gen.wrapping_add(1);
        self.steam_root = Some(root.to_owned());
        self.owned_by_dash = true;
        self.hidden_desktop = true;
        self.spawned_pid = Some(pid);
    }

    fn register(&mut self, serial: u64) -> u64 {
        self.active_games.insert(serial);
        self.session_gen
    }

    fn can_freeze(&self, expected_gen: u64) -> bool {
        self.owned_by_dash && !self.active_games.is_empty() && self.session_gen == expected_gen
    }

    fn freeze_once(
        &mut self,
        generation: u64,
        pids: impl IntoIterator<Item = u32>,
        mut suspend: impl FnMut(u32) -> bool,
    ) -> usize {
        if !self.can_freeze(generation) {
            return 0;
        }
        let before = self.frozen_pids.len();
        for pid in pids {
            if !self.frozen_pids.contains(&pid) && suspend(pid) {
                self.frozen_pids.push(pid);
            }
        }
        self.frozen_pids.len() - before
    }

    fn unregister(&mut self, serial: u64, auto_close: bool) -> Option<ShutdownPlan> {
        if !self.active_games.remove(&serial) || !self.active_games.is_empty() {
            return None;
        }
        if auto_close && self.owned_by_dash && self.cloud.settled() {
            return self.take_idle_owned();
        }
        self.session_gen = self.session_gen.wrapping_add(1);
        // Keep the mute guard alive when the user keeps the private client warm.
        let resume_pids = std::mem::take(&mut self.frozen_pids);
        Some(ShutdownPlan {
            resume_root: self.steam_root.clone().filter(|_| !resume_pids.is_empty()),
            resume_pids,
            ..ShutdownPlan::default()
        })
    }

    fn take_idle_owned(&mut self) -> Option<ShutdownPlan> {
        if self.retiring || !self.owned_by_dash || !self.active_games.is_empty() || !self.cloud.settled() {
            return None;
        }
        let shutdown_root = self.steam_root.take()?;
        self.session_gen = self.session_gen.wrapping_add(1);
        let resume_pids = std::mem::take(&mut self.frozen_pids);
        let resume_root = (!resume_pids.is_empty()).then(|| shutdown_root.clone());
        let shutdown_hidden = self.hidden_desktop;
        let spawned_pid = self.spawned_pid.take();
        self.owned_by_dash = false;
        self.hidden_desktop = false;
        Some(ShutdownPlan {
            generation: self.session_gen,
            idle_epoch: None,
            resume_pids,
            resume_root,
            shutdown_root: Some(shutdown_root),
            shutdown_hidden,
            spawned_pid,
            cloud: std::mem::take(&mut self.cloud),
            close_desktop: shutdown_hidden,
        })
    }

    // The permit normally excludes new launches. Never reassign a newer child
    // or re-freeze helpers that have already resumed, even on a late callback.
    fn keep_child(&mut self, plan: ShutdownPlan, retiring: bool) {
        if self.owned_by_dash || self.session_gen != plan.generation || !self.active_games.is_empty() {
            return;
        }
        let Some(root) = plan.shutdown_root else { return };
        self.owned_by_dash = true;
        self.hidden_desktop = plan.shutdown_hidden;
        self.steam_root = Some(root);
        self.spawned_pid = plan.spawned_pid;
        self.cloud = plan.cloud;
        self.retiring = retiring;
    }

    fn finish_retirement(
        &mut self,
        exited: impl FnOnce(&managed_cloud::Ledger, u32) -> bool,
    ) -> Result<Option<ShutdownPlan>, &'static str> {
        if !self.retiring || !exited(&self.cloud, self.spawned_pid.ok_or(FAILED)?) {
            return Ok(None);
        }
        self.retiring = false;
        let Some(plan) = self.take_idle_owned() else {
            self.retiring = true;
            return Err(FAILED);
        };
        Ok(Some(plan))
    }

    fn on_exit(&mut self, idle_transition: bool) -> ShutdownPlan {
        if idle_transition {
            if let Some(plan) = self.take_idle_owned() {
                return plan;
            }
        }
        ShutdownPlan {
            resume_pids: std::mem::take(&mut self.frozen_pids),
            resume_root: self.steam_root.clone(),
            close_desktop: idle_transition && self.hidden_desktop,
            ..ShutdownPlan::default()
        }
    }
}

// One startup or teardown at a time, including the actual Steam IPC and
// desktop cleanup. Never hold the synchronous session lock across a GPUI await.
fn transition() -> &'static futures_util::lock::Mutex<()> {
    static GATE: OnceLock<futures_util::lock::Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| futures_util::lock::Mutex::new(()))
}

pub(crate) type LaunchPermit = futures_util::lock::MutexGuard<'static, ()>;

#[cfg(test)]
pub(crate) fn try_launch_permit() -> Option<LaunchPermit> {
    transition().try_lock()
}

pub(crate) async fn launch_permit() -> LaunchPermit {
    transition().lock().await
}

// Keep only a weak reference to the real, already-scheduled teardown. The
// window close handler must not initiate its own shutdown or wait on a game
// that is still running. All elapsed times start at the observed game exit.
#[derive(Default)]
struct Finishing(Vec<std::sync::Weak<Instant>>);

impl Finishing {
    fn begin(&mut self, now: Instant) -> std::sync::Arc<Instant> {
        self.0.retain(|job| job.strong_count() != 0);
        let job = std::sync::Arc::new(now);
        self.0.push(std::sync::Arc::downgrade(&job));
        job
    }

    #[cfg(any(test, not(feature = "previews")))]
    fn pending(&self, now: Instant, grace: Duration) -> bool {
        self.0.iter().filter_map(std::sync::Weak::upgrade)
            .any(|start| now.saturating_duration_since(*start) < grace)
    }
}

static FINISHING: Mutex<Finishing> = Mutex::new(Finishing(Vec::new()));

pub(crate) fn begin_cleanup() -> Option<std::sync::Arc<Instant>> {
    Some(FINISHING.lock().ok()?.begin(Instant::now()))
}

#[cfg(not(feature = "previews"))]
pub(crate) fn cleanup_pending() -> bool {
    FINISHING.lock().is_ok_and(|jobs| {
        jobs.pending(Instant::now(), crate::instance::SHUTDOWN_GRACE)
    })
}

struct SessionManager {
    state: SessionState,
    #[cfg(not(any(test, feature = "previews")))]
    desktop: Option<DesktopHandle>,
}

fn session() -> &'static Mutex<SessionManager> {
    static SESSION: OnceLock<Mutex<SessionManager>> = OnceLock::new();
    SESSION.get_or_init(|| {
        Mutex::new(SessionManager {
            state: SessionState::default(),
            #[cfg(not(any(test, feature = "previews")))]
            desktop: None,
        })
    })
}

#[cfg(not(any(test, feature = "previews")))]
fn ensure_hidden_desktop() -> bool {
    let Ok(mut mgr) = session().lock() else {
        return false;
    };
    if mgr.desktop.is_some() {
        return true;
    }
    let name_w = wide(HIDDEN_DESKTOP_NAME);
    let handle = unsafe {
        CreateDesktopW(
            name_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            DESKTOP_ACCESS,
            std::ptr::null(),
        )
    };
    if handle == 0 {
        return false;
    }
    mgr.desktop = Some(DesktopHandle(handle));
    true
}

#[cfg(any(test, feature = "previews"))]
fn ensure_hidden_desktop() -> bool {
    false
}

#[cfg(not(any(test, feature = "previews")))]
fn close_retained_desktop() {
    let handle = session().lock().ok().and_then(|mut mgr| mgr.desktop.take());
    if let Some(DesktopHandle(h)) = handle {
        unsafe {
            CloseDesktop(h);
        }
    }
}

#[cfg(any(test, feature = "previews"))]
fn close_retained_desktop() {}

#[cfg(not(any(test, feature = "previews")))]
fn ntdll_proc(name: &[u8]) -> Option<unsafe extern "system" fn(*mut c_void) -> i32> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    unsafe {
        let module = GetModuleHandleW(wide("ntdll.dll").as_ptr());
        if module.is_null() {
            return None;
        }
        let proc = GetProcAddress(module, name.as_ptr())?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            unsafe extern "system" fn(*mut c_void) -> i32,
        >(proc))
    }
}

fn webhelper_in_root(path: &str, root: &Path) -> bool {
    let normalized = path.replace('/', "\\").to_lowercase();
    let prefix = format!(
        "{}\\bin\\cef\\",
        root.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    );
    normalized.starts_with(&prefix) && normalized.ends_with(r"\steamwebhelper.exe")
}

#[cfg(any(test, not(feature = "previews")))]
fn find_steam_webhelpers(root: &Path) -> Vec<u32> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::*,
    };
    let mut pids = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return pids;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&n| n == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if name.eq_ignore_ascii_case("steamwebhelper.exe")
                    && process_image_path(entry.th32ProcessID)
                        .is_some_and(|p| webhelper_in_root(&p, root))
                {
                    pids.push(entry.th32ProcessID);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    pids
}

#[cfg(not(any(test, feature = "previews")))]
fn suspend_and_trim(pid: u32, root: &Path) -> bool {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::OpenProcess};
    const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
    const PROCESS_SET_QUOTA: u32 = 0x0100;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    let Some(suspend) = ntdll_proc(b"NtSuspendProcess\0") else {
        return false;
    };
    unsafe {
        let handle = OpenProcess(
            PROCESS_SUSPEND_RESUME | PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if handle.is_null() {
            return false;
        }
        let ok = image_for_handle(handle).is_some_and(|p| webhelper_in_root(&p, root))
            && suspend(handle) == 0;
        if ok {
            SetProcessWorkingSetSizeEx(handle, usize::MAX, usize::MAX, 0);
        }
        CloseHandle(handle);
        ok
    }
}

#[cfg(not(any(test, feature = "previews")))]
fn resume_pid(pid: u32, root: &Path) {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::OpenProcess};
    const PROCESS_SUSPEND_RESUME: u32 = 0x0800;
    use windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
    let Some(resume) = ntdll_proc(b"NtResumeProcess\0") else {
        return;
    };
    unsafe {
        let handle = OpenProcess(
            PROCESS_SUSPEND_RESUME | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if !handle.is_null() {
            if image_for_handle(handle).is_some_and(|p| webhelper_in_root(&p, root)) {
                let _ = resume(handle);
            }
            CloseHandle(handle);
        }
    }
}

#[cfg(not(any(test, feature = "previews")))]
fn resume_webhelpers(pids: &[u32], root: &Path) {
    for &pid in pids {
        resume_pid(pid, root);
    }
}

#[cfg(any(test, feature = "previews"))]
fn resume_webhelpers(_pids: &[u32], _root: &Path) {}

fn owns_active_process(spawned: Option<u32>, active: u32, verified: bool) -> bool {
    active != 0 && spawned == Some(active) && verified
}

#[cfg(not(any(test, feature = "previews")))]
fn request_shutdown(root: &Path, plan: &ShutdownPlan) -> bool {
    if !super::steam_runtime::is_managed_root(root) {
        return false;
    }
    let exe = root.join("steam.exe");
    let wait_pid_deadline = Instant::now() + SHUTDOWN_TIMEOUT;
    // A bootstrap process can outlive cancellation and register its PID later.
    // Wait only on the handle we obtained when creating our own child.
    let Some(pid) = plan.spawned_pid else { return false };
    while Instant::now() < wait_pid_deadline && plan.cloud.owns_live(Some(pid)) {
        if !plan.permitted(idle_epoch()) {
            return false;
        }
        let active = number(ACTIVE, "pid");
        if owns_active_process(plan.spawned_pid, active, running(pid, &exe)) {
            if !super::steam_runtime::owns_installation(root)
                || isolation::check_shutdown(root, plan).is_err()
            {
                return false;
            }
            let Ok(_binary) = verified_launch_binary(&exe) else { return false };
            if !plan.cloud.recheck(root, pid)
                || spawn_steam_on_desktop(&exe, root, &["-shutdown"], &[], Some(plan)).is_err()
            {
                return false;
            }
            // Give -shutdown its own grace window after delivery.
            let exit_deadline = Instant::now() + SHUTDOWN_TIMEOUT;
            while Instant::now() < exit_deadline && plan.cloud.owns_live(Some(pid)) {
                std::thread::sleep(Duration::from_millis(200));
            }
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // If the child is still bootstrapping before ActiveProcess\pid was published
    // and no game is active, terminate only our verified owned child handle.
    if plan.cloud.owns_live(Some(pid))
        && plan.permitted(idle_epoch())
        && number(ACTIVE, "pid") != pid
        && quiet::explicitly_zero(r"Software\Valve\Steam", "RunningAppID")
    {
        return plan.cloud.terminate_child(pid);
    }
    false
}

impl ShutdownPlan {
    fn shutdown_target(
        &self,
        root: &Path,
        alive: impl FnOnce(u32) -> bool,
    ) -> Result<u32, &'static str> {
        let pid = self.spawned_pid.ok_or(CHANGED)?;
        if self.shutdown_hidden && self.shutdown_root.as_deref() == Some(root)
            && !matches!(pid, 0 | u32::MAX) && alive(pid)
        {
            Ok(pid)
        } else {
            Err(CHANGED)
        }
    }

    fn permitted(&self, current: u64) -> bool {
        self.idle_epoch.is_none_or(|epoch| epoch == current)
    }
}

fn execute_plan(plan: ShutdownPlan) -> bool {
    if let Some(root) = plan.resume_root.as_deref() {
        resume_webhelpers(&plan.resume_pids, root);
    }
    if let Some(root) = plan.shutdown_root.as_deref() {
        #[cfg(not(any(test, feature = "previews")))]
        let requested = request_shutdown(root, &plan);
        #[cfg(any(test, feature = "previews"))]
        let requested = { let _ = root; false };
        if plan.cloud.owns_live(plan.spawned_pid) {
            // A rejected check must leave the session usable. A pending
            // shutdown must prevent attachment until the old child exits.
            if let Ok(mut mgr) = session().lock() {
                mgr.state.keep_child(plan, requested);
            }
            return requested;
        }
        super::steam_audio::stop_muting(true);
        // The shutdown relay may outlive the main PID for a few frames.
        // Retry briefly, always deferring to a live Steam process.
        isolation::restore_on_exit();
    }
    if plan.close_desktop {
        close_retained_desktop();
    }
    plan.shutdown_root.is_some()
}

// The previous shutdown command was accepted but did not complete within
// the grace period. A later launch must not attach to that retiring client.
fn waiting_for_retirement() -> Result<bool, &'static str> {
    let mut mgr = session().lock().map_err(|_| FAILED)?;
    let state = &mut mgr.state;
    let Some(plan) = state.finish_retirement(managed_cloud::Ledger::child_exited)? else {
        return Ok(state.retiring);
    };
    drop(mgr);
    execute_plan(plan);
    Ok(false)
}

pub(crate) fn register_session(serial: u64, root: &Path) -> Option<u64> {
    if !super::steam_runtime::is_managed_root(root) {
        return None;
    }
    session()
        .lock()
        .ok()
        .map(|mut mgr| {
            let state = &mut mgr.state;
            if state.owned_by_dash {
                state.cloud.register(serial, state.active_games.is_empty());
            }
            state.register(serial)
        })
}

pub(crate) fn freeze_webhelpers(root: &Path, expected_gen: u64) -> usize {
    #[cfg(any(test, feature = "previews"))]
    {
        let _ = (root, expected_gen);
        0
    }
    #[cfg(not(any(test, feature = "previews")))]
    {
        if !super::steam_runtime::is_managed_root(root) {
            return 0;
        }
        let Ok(mut mgr) = session().lock() else {
            return 0;
        };
        let state = &mut mgr.state;
        if !state.can_freeze(expected_gen)
            || state.steam_root.as_deref() != Some(root)
            || !state.cloud.owns_live(state.spawned_pid)
            || !state
                .spawned_pid
                .is_some_and(|pid| running(pid, &root.join("steam.exe")))
        {
            return 0;
        }
        state.freeze_once(expected_gen, find_steam_webhelpers(root), |pid| {
            suspend_and_trim(pid, root)
        })
    }
}

/// Resumes any orphaned suspended `steamwebhelper.exe` processes and clears
/// any lingering mute left behind if DASH was force-terminated previously.
#[cfg(not(any(test, feature = "previews")))]
pub(crate) fn recover_on_startup() {
    // Recovery must not unmute or resume a new session launched at startup.
    let Some(_permit) = transition().try_lock() else {
        return;
    };
    if !session()
        .lock()
        .is_ok_and(|mgr| !mgr.state.owned_by_dash && mgr.state.active_games.is_empty())
    {
        return;
    }
    if let Some(root) = super::steam_runtime::resolve_steam_root() {
        let pids = find_steam_webhelpers(&root);
        resume_webhelpers(&pids, &root);
        super::steam_audio::unmute_steam_in(&root);
    }
}

pub(crate) async fn unregister_session(
    serial: u64,
    close_epoch: Option<u64>,
    cloud: Option<dash_cm::cloud::Cloud>,
    executor: gpui::BackgroundExecutor,
) {
    // Keep the game registered until Cloud finishes. Another launch can run
    // meanwhile, and a new process cannot receive an old watcher's result.
    let check = session()
        .lock()
        .ok()
        .and_then(|mgr| mgr.state.cloud.job(serial));
    if let Some(check) = check {
        check.finish(executor, cloud).await;
    }
    let _permit = launch_permit().await;
    let plan = session()
        .lock()
        .ok()
        .and_then(|mut mgr| mgr.state.unregister(serial, close_epoch == Some(idle_epoch())));
    if let Some(mut plan) = plan {
        plan.idle_epoch = close_epoch;
        execute_plan(plan);
    }
}

pub(crate) fn cleanup_on_exit() {
    // GPUI may be shutting down between the final account check and the
    // game command. Never shut down that client or block the executor here.
    let permit = transition().try_lock();
    let Some(plan) = session()
        .lock()
        .ok()
        .map(|mut mgr| mgr.state.on_exit(permit.is_some()))
    else {
        return;
    };
    let should_shutdown = plan.shutdown_root.is_some();
    let exited = execute_plan(plan);
    // Only restore audio when the hidden Steam process actually exited.
    // If Steam stayed running (active game or rejected shutdown), keep it muted.
    let restore = should_shutdown && exited && !session()
        .lock()
        .is_ok_and(|mgr| mgr.state.cloud.owns_live(mgr.state.spawned_pid));
    super::steam_audio::stop_muting(restore);
    // An earlier attempt may have raced a short-lived shutdown relay, or
    // failed before spawning a child. Neither produces a new shutdown plan.
    if permit.is_some() && session().lock().is_ok_and(|mgr| {
        mgr.state.active_games.is_empty() && !mgr.state.cloud.owns_live(mgr.state.spawned_pid)
    }) {
        isolation::restore_on_exit();
    }
}

// Caller holds the launch permit. Failed launches never insert a synthetic
// game and cannot unregister a watcher with the same game id.
pub(crate) fn shutdown_idle_owned_steam() -> bool {
    let plan = session()
        .lock()
        .ok()
        .and_then(|mut mgr| mgr.state.take_idle_owned());
    let Some(plan) = plan else {
        return false;
    };
    execute_plan(plan)
}

/// Clears only non-essential Steam client caches (`httpcache`, `htmlcache`,
/// `logs`, `dumps`). Never touches binaries, manifests, games, or accounts.
pub(crate) fn clear_steam_cache() -> Result<u64, &'static str> {
    if cfg!(any(test, feature = "previews")) {
        return Ok(0);
    }
    let root = super::steam_runtime::resolve_steam_root().ok_or(UNAVAILABLE)?;
    if !root.is_absolute() || !root.is_dir() {
        return Err(CACHE_FAILED);
    }
    let _guard = super::steam_runtime::try_setup_lock(&root).map_err(|_| CACHE_BUSY)?;
    if !super::steam_runtime::owns_installation(&root) {
        return Err(CACHE_FAILED);
    }
    if runtime_busy(&root) {
        return Err(CACHE_BUSY);
    }
    clear_steam_cache_in(&root)
}

fn clear_steam_cache_in(root: &Path) -> Result<u64, &'static str> {
    const TARGETS: &[&str] = &[r"appcache\httpcache", r"config\htmlcache", "logs", "dumps"];
    fn remove_contents(dir: &Path) -> u64 {
        let Ok(meta) = fs::symlink_metadata(dir) else {
            return 0;
        };
        if !meta.is_dir() || (meta.file_attributes() & REPARSE_POINT) != 0 {
            return 0;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return 0;
        };
        let mut freed = 0u64;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(m) = fs::symlink_metadata(&path) else {
                continue;
            };
            if (m.file_attributes() & REPARSE_POINT) != 0 {
                continue;
            }
            if m.is_dir() {
                freed = freed.saturating_add(remove_contents(&path));
                let _ = fs::remove_dir(&path);
            } else if m.is_file() {
                let len = m.len();
                if fs::remove_file(&path).is_ok() {
                    freed = freed.saturating_add(len);
                }
            }
        }
        freed
    }
    let Ok(root_meta) = fs::symlink_metadata(root) else {
        return Err(CACHE_FAILED);
    };
    if !root_meta.is_dir() || (root_meta.file_attributes() & REPARSE_POINT) != 0 {
        return Err(CACHE_FAILED);
    }
    let mut total = 0u64;
    for rel in TARGETS {
        let path = root.join(rel);
        if !crate::install::is_local_folder(&path) {
            continue;
        }
        total = total.saturating_add(remove_contents(&path));
    }
    Ok(total)
}

// A bootstrapper can exit before the updated Steam publishes its PID. Require
// consecutive empty snapshots, never just elapsed time across sleep or a stall.
const RESTART_GRACE: Duration = Duration::from_secs(10);
const MAX_SAMPLE_GAP: Duration = Duration::from_secs(2);

struct StartupGap {
    registry_pid: u32,
    since: Instant,
    last: Instant,
}

pub(crate) struct Client {
    exe: PathBuf,
    owner: u64,
    appid: u32,
    installed_game: Option<(PathBuf, String)>,
    connection: Connection,
    private_install: bool,
    binding: Option<live::Live>,
    suppress_steam_overlay: bool,
    login: Option<startup::Probe>,
    update: Option<updater::Activity>,
    started_by_dash: bool,
    started_on_hidden_desktop: bool,
    spawned_pid: Option<u32>,
    rejected_at: Option<Instant>,
    startup_gap: Option<StartupGap>,
}

#[derive(Debug, PartialEq, Eq)]
enum Connection {
    Required,
    Starting,
    Attached(u32),
}

impl Connection {
    fn check(&self, live: bool, pid: u32) -> Result<(), &'static str> {
        if matches!(self, Self::Attached(old) if !live || *old != pid) {
            return Err(CHANGED);
        }
        Ok(())
    }
}

// Reading the Cloud/content checkpoints can take time on a busy disk.
// Recheck the bound PID and account after claiming, for both launch routes.
fn checked_claim<T>(
    mut status: impl FnMut() -> Result<State, &'static str>,
    claim: impl FnOnce() -> T,
) -> Result<T, &'static str> {
    let mut check = || match status()? {
        State::Ready => Ok(()),
        State::DifferentUser => Err(WRONG_USER),
        _ => Err(TIMEOUT),
    };
    check()?;
    let session = claim();
    check()?;
    Ok(session)
}

fn connection(live_pid: Option<u32>) -> Connection {
    live_pid
        .map(Connection::Attached)
        .unwrap_or(Connection::Required)
}

/// Steamworks delivers a join callback via the current client. An invite
/// cannot give us the right to start a second copy of a personal client.
pub(crate) fn join_running(owner: u64, peer: u64, lobby: dash_cm::Lobby) -> Result<(), &'static str> {
    let Some(Installation(root, Some(pin))) = live::installation() else {
        return Err("Для этой игры примите приглашение в самой игре. DASH не управляет её сеансом Steam.");
    };
    let exe = root.join("steam.exe");
    let pid = pin.pid();
    pin.check_owner(owner)?;
    pin.check(&root, pid)?;
    let _binary = verified_handoff_binary(&exe)?;
    if !running(pid, &exe)
        || super::steam_activity() != (lobby.app, owner as u32)
        || state(true, number(ACTIVE, "ActiveUser"), owner) != State::Ready
    {
        return Err(CHANGED);
    }
    let invite = format!("steam://joinlobby/{}/{}/{}", lobby.app, lobby.id(), peer);
    pin.check(&root, pid)?;
    if state(true, number(ACTIVE, "ActiveUser"), owner) != State::Ready {
        return Err(WRONG_USER);
    }
    spawn_steam_on_desktop(&exe, &root, &["-silent", &invite], NO_OVERLAY_ENV, None).map(|_| ())
}

/// Resolving this once before setup prevents a stale registry entry from
/// steering the installer or its maintenance calls into a different tree.
pub(crate) struct Installation(PathBuf, Option<live::Live>);

impl Installation {
    fn disk(root: PathBuf) -> Self {
        Self(root, None)
    }
}

fn active_installation() -> Result<Option<Installation>, &'static str> {
    if let Some(active) = live::installation() {
        return Ok(Some(active));
    }
    if let Some(active) = live::registered()? {
        return Ok(Some(active));
    }
    // A restarted updater is a writer, so identify it before applying the
    // cold-start exclusion. This path can only return a read-only pin.
    live::after_update()
}

#[cfg(not(any(test, feature = "previews")))]
pub(crate) fn runtime_status() -> String {
    // Assess the private profile independently. A compatible running
    // session does not make an occupied profile safe for a future cold start.
    let managed = super::steam_runtime::resolve_steam_root();
    let installed = managed.is_some();
    let managed_verified = managed.as_ref().is_some_and(|root| {
        super::steam_runtime::owns_installation(root)
            && verified_launch_binary(&root.join("steam.exe")).is_ok()
    });
    let profile_conflict = check_isolation().is_err();
    let active = active_installation();
    let registered_verified = matches!(&active,
        Ok(Some(Installation(_, Some(pin)))) if pin.borrowed());
    let (route, saved_selector) = match active {
        Ok(Some(Installation(_, Some(pin)))) if pin.borrowed() => ("borrowed", false),
        Ok(Some(_)) => ("managed", false),
        Ok(None) if managed_verified && !profile_conflict => {
            ("managed", managed.as_ref().is_some_and(|root| remembered::saved_owner(root, false).is_some()))
        }
        _ => ("none", false),
    };
    format!("installed={installed} registered_verified={registered_verified} profile_conflict={profile_conflict} saved_selector={saved_selector} managed_verified={managed_verified} route={route}")
}

fn registered_at(root: &Path) -> bool {
    isolation::registered_root().is_some_and(|path| isolation::same(&path, root))
}

// Keep this handle through process creation. The publisher check and the
// read-only sharing lock must cover the same executable for either route.
pub(super) fn verified_launch_binary(exe: &Path) -> Result<fs::File, &'static str> {
    isolation::verified_executable(exe).ok_or("Не удалось подтвердить установку Steam.")
}

// A cold or managed handoff always requires our own installation.
// A borrowed client retains its existing signed file handle and cannot
// reach any path that launches, replaces or shuts down Steam.
fn verified_handoff_binary(exe: &Path) -> Result<fs::File, &'static str> {
    let root = exe.parent().ok_or(UNAVAILABLE)?;
    if !super::steam_runtime::owns_installation(root) {
        return Err(CHANGED);
    }
    check_isolation()?;
    verified_launch_binary(exe)
}

fn installation() -> Option<Installation> {
    super::steam_runtime::resolve_steam_root().map(Installation::disk)
}

pub(crate) enum Preparation {
    Ready(Option<Installation>),
    Setup { updating: bool },
}

// A shutdown plan temporarily owns the live handle. Resolve the route only
// after teardown has either restored that handle or observed the child exit.
pub(crate) fn prepare_for_play(
    _permit: &LaunchPermit,
    bootstrapping: bool,
    update: bool,
) -> Result<Preparation, &'static str> {
    // This is the background launch worker. A slow client can outlive
    // -shutdown's grace period. Wait on this exact process outside the
    // session mutex, then recheck its identity before choosing a route.
    let retiring = {
        let mgr = session().lock().map_err(|_| FAILED)?;
        let state = &mgr.state;
        if state.retiring {
            Some(state.cloud.retiring_child(state.spawned_pid).ok_or(CHANGED)?)
        } else {
            None
        }
    };
    if let Some(child) = retiring {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        unsafe {
            WaitForSingleObject(child.handle.as_raw_handle(), SHUTDOWN_TIMEOUT.as_millis() as u32);
        }
        if waiting_for_retirement()? {
            return Err("Steam не завершил предыдущий сеанс. Дождитесь окончания синхронизации игры.");
        }
    }
    select_runtime(
        active_installation()?,
        bootstrapping,
        update,
        check_isolation,
    )
}

fn select_runtime(
    active: Option<Installation>,
    bootstrapping: bool,
    update: bool,
    check_private: impl FnOnce() -> Result<(), &'static str>,
) -> Result<Preparation, &'static str> {
    // A live DASH child or compatible registered client needs no package job.
    if let Some(found) = active {
        if found.1.is_none() {
            return Err(CHANGED);
        }
        return Ok(Preparation::Ready(Some(found)));
    }
    check_private()?;
    let installed = if bootstrapping { None } else { installation() };
    let missing = installed.is_none() && !cfg!(any(test, feature = "previews"));
    if missing {
        return missing_runtime(bootstrapping, live::after_update);
    }
    if bootstrapping || update && !downloads_may_run(&super::steam_runtime::managed_root()) {
        return Ok(Preparation::Setup { updating: true });
    }
    Ok(Preparation::Ready(installed))
}

fn missing_runtime(
    bootstrapping: bool,
    probe: impl FnOnce() -> Result<Option<Installation>, &'static str>,
) -> Result<Preparation, &'static str> {
    if !bootstrapping {
        if let Some(active) = probe()? {
            return Ok(Preparation::Ready(Some(active)));
        }
    }
    Ok(Preparation::Setup { updating: false })
}

impl Client {
    pub(crate) fn for_launch(
        installation: Option<Installation>,
        owner: u64,
        appid: u32,
        suppress_steam_overlay: bool,
    ) -> Result<Self, &'static str> {
        if !dash_cm::is_person(owner) || matches!(appid, 0 | u32::MAX) {
            return Err(FAILED);
        }
        let Installation(root, binding) = installation.ok_or(UNAVAILABLE)?;
        let private_install = super::steam_runtime::is_managed_root(&root);
        if let Some(pin) = &binding {
            if private_install == pin.borrowed() {
                return Err(CHANGED);
            }
            pin.check_owner(owner)?;
        } else {
            if !private_install || !super::steam_runtime::owns_installation(&root) {
                return Err(CHANGED);
            }
            check_isolation()?;
        }
        let exe = root.join("steam.exe");
        // Only a private installation may ever enter the cold launch state.
        let connection = connection(binding.as_ref().map(live::Live::pid));
        Ok(Self {
            exe,
            owner,
            appid,
            installed_game: None,
            connection,
            private_install,
            binding,
            suppress_steam_overlay,
            login: None,
            update: None,
            started_by_dash: false,
            started_on_hidden_desktop: false,
            spawned_pid: None,
            rejected_at: None,
            startup_gap: None,
        })
    }

    pub(crate) fn root(&self) -> &Path {
        self.exe.parent().expect("Steam installation")
    }

    pub(crate) fn set_installed_game(&mut self, dir: PathBuf, build: String) {
        if self.managed() && !self.reuse_only() {
            self.installed_game = Some((dir, build));
        }
    }

    // Called with the setup lock already held. An install may have finished
    // before this client existed, or while it was busy with another game.
    fn register_installed_game(&self) -> Result<(), &'static str> {
        let Some((dir, build)) = &self.installed_game else { return Ok(()) };
        if !self.managed() || self.binding.is_some() || self.connection != Connection::Required {
            return Err(CHANGED);
        }
        if crate::library::installed_build(dir, self.appid).as_ref() != Some(build) {
            return Err("Установка игры изменилась. Повторите запуск.");
        }
        try_register_library(self.root(), dir);
        Ok(())
    }

    pub(crate) fn managed(&self) -> bool {
        self.private_install
    }

    pub(crate) fn reuse_only(&self) -> bool {
        self.binding.as_ref().is_some_and(live::Live::reuse_only)
    }

    pub(crate) fn started_by_dash(&self) -> bool {
        self.started_by_dash && super::steam_runtime::is_managed_root(self.root())
    }

    pub(crate) fn started_on_hidden_desktop(&self) -> bool {
        self.started_on_hidden_desktop
    }

    fn status(&self) -> Result<(State, u32), &'static str> {
        let pid = number(ACTIVE, "pid");
        let active = number(ACTIVE, "ActiveUser");
        let live = running(pid, &self.exe) && pid == number(ACTIVE, "pid");
        self.connection.check(live, pid)?;
        if let Some(binding) = &self.binding {
            binding.check(self.root(), pid)?;
        }
        if !live {
            return Ok((State::Closed, pid));
        }
        let current = number(ACTIVE, "ActiveUser");
        let status = sampled_state(self.owner, (pid, active), (number(ACTIVE, "pid"), current))?;
        if self.reuse_only() && status != State::Ready {
            return Err(CHANGED);
        }
        Ok((status, pid))
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.current_dir(self.root()).arg("-silent");
        cmd
    }

    fn start_args(&self) -> Result<&'static [&'static str], &'static str> {
        if !self.managed() || self.binding.is_some() {
            return Err(CHANGED);
        }
        Ok(MINIMAL_START_ARGS)
    }

    fn startup_env(&self) -> &'static [(&'static str, &'static str)] {
        if self.suppress_steam_overlay { NO_OVERLAY_ENV } else { &[] }
    }

    fn spawn_background(&self) -> Result<Spawned, &'static str> {
        let args = self.start_args()?;
        if !ensure_hidden_desktop() {
            return Err("Не удалось подготовить фоновый запуск игры.");
        }
        spawn_steam_on_desktop(&self.exe, self.root(), args, self.startup_env(), None)
    }

    // Called on the background executor. A closed or signed-out client must never
    // receive the game command until the selected account has signed in.
    pub(crate) fn ready(&mut self) -> Result<ReadyState, &'static str> {
        if cfg!(any(test, feature = "previews")) {
            return Err(FAILED);
        }
        if let Some(binding) = &self.binding {
            let (status, _) = self.status()?;
            self.started_on_hidden_desktop = self.managed();
            // Allow an idle DASH-owned hidden Steam child to switch accounts cleanly
            // instead of permanently returning WRONG_USER.
            if status == State::DifferentUser
                && self.managed()
                && matches!(binding, live::Live::Child(_))
            {
                if shutdown_idle_owned_steam() {
                    self.binding = None;
                    self.connection = Connection::Required;
                    return Ok(ReadyState::Waiting);
                }
                return Err(WRONG_USER);
            }
            return live::readiness(status);
        }
        if !self.managed() {
            return Err(CHANGED);
        }
        if self.connection == Connection::Required && waiting_for_retirement()? {
            return Ok(ReadyState::Waiting);
        }
        // The updater may replace the original PID before publishing the new
        // one. Polling is read-only. Revalidate the replacement before dispatch.
        if self.connection != Connection::Starting {
            check_isolation()?;
        }
        let (status, pid) = self.status()?;
        self.poll_state(status, pid)
    }

    fn poll_state(&mut self, status: State, pid: u32) -> Result<ReadyState, &'static str> {
        // A replacement process may serve the selected account after an
        // update. It does not inherit the original process's shutdown rights.
        if !self.managed() || self.binding.is_some() {
            return Err(CHANGED);
        }
        // The updater can publish its new PID before the original handle
        // signals exit. Use the same bounded grace as desktop initialization.
        if self.updater_overlap(status, pid, |root| live::current(root).map(|child| child.pid)) {
            return self.wait_for_restart(Instant::now(), pid);
        }
        match status {
            State::Ready => {
                let now = Instant::now();
                let root = self.exe.parent().expect("Steam root");
                if self.started_by_dash && self.login.as_mut().is_some_and(|p| {
                    !p.library_ready(root, pid, now)
                }) {
                    return Ok(ReadyState::LoadingLibrary);
                }
                self.attach_ready(pid, now, desktop::on_dash_desktop, live::after_update)
            }
            State::DifferentUser => {
                if self.private_install && self.spawned_pid == Some(pid) && shutdown_idle_owned_steam() {
                    self.connection = Connection::Required;
                    Ok(ReadyState::Waiting)
                } else {
                    Err(WRONG_USER)
                }
            }
            State::Closed if self.connection == Connection::Required => {
                if cfg!(any(test, feature = "previews")) {
                    return Err(FAILED);
                }
                let _setup_guard = super::steam_runtime::try_setup_lock(self.root())?;
                if !super::steam_runtime::owns_installation(self.root())
                    || !super::steam_runtime::is_installed(self.root()) {
                    return Err("Модуль Steam не установлен полностью. Повторите подготовку в настройках DASH.");
                }
                check_isolation()?;
                if launch_busy() {
                    // Another request or the updater can be ahead of ActiveProcess.
                    // Give this exact installation time to publish its PID. Never
                    // spawn over it, or send the request to another installation.
                    if writer_in_snapshot(0, Some(self.root())) == Some(true) {
                        return Ok(ReadyState::Waiting);
                    }
                    return Err(EXTERNAL);
                }
                // Verify once on this worker. A client or another account can
                // become active during validation, so bind the saved selection
                // afterwards and keep the checked image locked through spawn.
                let _binary = verified_launch_binary(&self.exe)?;
                if launch_busy() {
                    return Ok(ReadyState::Waiting);
                }
                self.register_installed_game()?;
                // Always provision fresh SSO credentials when available so the
                // target owner has a valid DPAPI ConnectCache entry, MostRecent=1,
                // and HKCU AutoLoginUser even if loginusers.vdf already existed.
                isolation::prepare_profile(self.root())?;
                #[cfg(not(any(test, feature = "previews")))]
                if let Some(creds) = load_sso_credentials(self.owner) {
                    sso::provision_account(
                        self.root(),
                        self.owner,
                        &creds.account_name,
                        &creds.refresh_token,
                    ).inspect_err(|_| isolation::restore_managed_registry())?;
                }
                if !remembered::can_resume(self.root(), self.owner, false) {
                    isolation::restore_managed_registry();
                    return Err(LOGIN_REQUIRED);
                }
                if self.suppress_steam_overlay {
                    let _ = sso::disable_steam_overlay_in_localconfig(
                        self.root(),
                        self.owner,
                        self.appid,
                    );
                }
                self.rejected_at = None;
                self.startup_gap = None;
                self.login = Some(startup::Probe::begin(self.root()));
                self.update = Some(updater::Activity::begin(self.root()));
                super::steam_audio::start_muting(self.root());
                let child = self.spawn_background().inspect_err(|_| {
                    super::steam_audio::stop_muting(true);
                    isolation::restore_managed_registry();
                    close_retained_desktop();
                })?;
                self.spawned_pid = Some(child.pid);
                if let Ok(mut mgr) = session().lock() {
                    mgr.state.spawned(self.root(), child.pid);
                    mgr.state.cloud.bind(child);
                }
                self.started_on_hidden_desktop = true;
                super::log("steam launch: background desktop");
                self.connection = Connection::Starting;
                self.started_by_dash = true;
                Ok(ReadyState::Waiting)
            }
            // The updater can restart before publishing ActiveProcess\\pid.
            // Track its phase in both states; the outer loop owns the deadline.
            State::Connecting | State::Closed
                if self.started_by_dash || self.started_on_hidden_desktop =>
            {
                if let Some(probe) = self.login.as_mut() {
                    if probe.poll(self.exe.parent().expect("Steam root")) {
                        let since = self.rejected_at.get_or_insert_with(Instant::now);
                        if since.elapsed() >= Duration::from_secs(2) {
                            return Err(LOGIN_REJECTED);
                        }
                    } else {
                        self.rejected_at = None;
                    }
                }
                let root = self.exe.parent().expect("Steam root");
                let booting = status == State::Closed
                    && self.spawned_pid.is_some_and(|id| running(id, &self.exe));
                let updating = self
                    .update
                    .as_mut()
                    .is_some_and(|u| u.poll(root, booting, Instant::now()));
                let missing = status == State::Closed && !booting;
                self.wait_for_startup(Instant::now(), pid, updating, missing, |spawned| {
                    (writer_in_snapshot(spawned, None), number(ACTIVE, "pid"))
                })
            }
            _ => Ok(ReadyState::Waiting),
        }
    }

    fn updater_overlap(
        &self,
        status: State,
        pid: u32,
        original: impl FnOnce(&Path) -> Option<u32>,
    ) -> bool {
        matches!(status, State::Connecting | State::Ready)
            && self.started_on_hidden_desktop
            && self.spawned_pid.is_some_and(|old| old != pid && original(self.root()) == Some(old))
    }

    fn attach_ready(
        &mut self,
        pid: u32,
        now: Instant,
        hidden: impl FnOnce(u32) -> bool,
        successor: impl FnOnce() -> Result<Option<Installation>, &'static str>,
    ) -> Result<ReadyState, &'static str> {
        // A self-update may replace the process. The original process's
        // desktop is no evidence about its successor. Don't bind its PID
        // until its UI threads have had time to initialise on our desktop.
        let replaced = self.started_on_hidden_desktop
            && self.spawned_pid.is_some_and(|spawned| spawned != pid);
        if replaced {
            if !hidden(pid) {
                return self.wait_for_restart(now, pid);
            }
            let Some(Installation(root, Some(pin @ live::Live::Updated { .. }))) = successor()? else {
                return Err(CHANGED);
            };
            if root != self.root() || pin.pid() != pid {
                return Err(CHANGED);
            }
            pin.check_owner(self.owner)?;
            self.binding = Some(pin);
            self.started_by_dash = false;
        } else if !self.started_on_hidden_desktop {
            // Reattaching only affects routing. It grants no shutdown rights.
            self.started_on_hidden_desktop = hidden(pid);
        }
        self.startup_gap = None;
        self.connection = connection(Some(pid));
        Ok(ReadyState::Ready)
    }

    fn wait_for_startup(
        &mut self,
        now: Instant,
        pid: u32,
        updating: bool,
        missing: bool,
        snapshot: impl FnOnce(u32) -> (Option<bool>, u32),
    ) -> Result<ReadyState, &'static str> {
        if !updating && missing && self.connection == Connection::Starting {
            if let Some(spawned) = self.spawned_pid {
                // Inaccessible processes still count as potential writers.
                let (writers, after) = snapshot(spawned);
                if !may_write(pid, after, writers) {
                    return self.wait_for_restart(now, pid);
                }
            }
        }
        self.startup_gap = None;
        Ok(if updating {
            ReadyState::Updating
        } else {
            ReadyState::Waiting
        })
    }

    fn wait_for_restart(&mut self, now: Instant, pid: u32) -> Result<ReadyState, &'static str> {
        let since = self
            .startup_gap
            .take()
            .filter(|gap| {
                gap.registry_pid == pid && now.saturating_duration_since(gap.last) <= MAX_SAMPLE_GAP
            })
            .map_or(now, |gap| gap.since);
        if now.saturating_duration_since(since) >= RESTART_GRACE {
            return Err(CHANGED);
        }
        self.startup_gap = Some(StartupGap {
            registry_pid: pid,
            since,
            last: now,
        });
        Ok(ReadyState::Waiting)
    }

    /// Hold the verified binary until the game command is dispatched.
    fn prepare_handoff(&self, direct: bool) -> Result<Option<fs::File>, &'static str> {
        if cfg!(any(test, feature = "previews"))
            || !matches!(self.connection, Connection::Attached(_))
        {
            return Err(CHANGED);
        }
        let binary = if self.reuse_only() {
            // The read-only pin holds both process and publisher handles.
            // There must never be an -applaunch IPC fallback on this route.
            if !direct || (self.managed() && !super::steam_runtime::published_for_live_client(self.root())) {
                return Err(CHANGED);
            }
            None
        } else {
            if !self.managed() || (self.binding.is_some() && (!direct || !self.started_on_hidden_desktop)) {
                return Err(CHANGED);
            }
            Some(verified_handoff_binary(&self.exe)?)
        };
        checked_claim(
            || self.status().map(|s| s.0),
            || {
                if !self.reuse_only() {
                    managed_cloud::capture(self, direct);
                }
            },
        )?;
        Ok(binary)
    }

    pub(crate) fn dispatch<T>(
        &self,
        direct: bool,
        launch: impl FnOnce() -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        let _binary = self.prepare_handoff(direct)?;
        launch()
    }

    fn launch_command(
        &self,
        extra: &str,
        lobby: Option<dash_cm::Lobby>,
    ) -> Result<Command, &'static str> {
        if !self.managed() || self.binding.is_some() {
            return Err(CHANGED);
        }
        let mut cmd = self.command();
        // Steam applies its own default executable, working directory and
        // publisher arguments. Repeating those here turns them into overrides.
        cmd.arg("-applaunch")
            .arg(self.appid.to_string())
            .args(crate::install::options::parse(extra)?);
        if let Some(lobby) = lobby {
            if lobby.app != self.appid {
                return Err(FAILED);
            }
            cmd.args(lobby.launch_args());
        }
        Ok(cmd)
    }

    pub(crate) fn launch(
        self,
        extra: &str,
        lobby: Option<dash_cm::Lobby>,
    ) -> Result<(), &'static str> {
        let mut cmd = self.launch_command(extra, lobby)?;
        if cfg!(any(test, feature = "previews")) {
            return Err(FAILED);
        }
        // The relay's exit is independent of the actual game process.
        self.dispatch(false, || cmd.spawn().map_err(|_| FAILED))
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const OWNER: u64 = 0x0110_0001_0000_0012;
    const SPACE_MARINE: u32 = 2_183_900;

    #[test]
    fn resetting_an_empty_slot_preserves_other_connected_accounts() {
        let id = 0x0110_0001_0012_3400;
        set_sso_credentials(id, "fixture".into(), "fixture".into());
        clear_sso_credentials(None);
        clear_sso_credentials(Some(id + 1));
        assert!(sso_map().lock().unwrap().contains_key(&id));
        clear_sso_credentials(Some(id));
        assert!(!sso_map().lock().unwrap().contains_key(&id));
    }

    pub(super) fn test_client(appid: u32) -> Client {
        Client {
            exe: r"C:\Games\Steam\steam.exe".into(),
            owner: OWNER,
            appid,
            installed_game: None,
            connection: Connection::Attached(42),
            private_install: true,
            binding: None,
            suppress_steam_overlay: true,
            login: None,
            update: None,
            started_by_dash: false,
            started_on_hidden_desktop: false,
            spawned_pid: None,
            rejected_at: None,
            startup_gap: None,
        }
    }

    #[test]
    #[ignore = "DASH_RUNTIME_STEAM_EXE points to a local copy of steam.exe, read-only"]
    fn managed_launch_accepts_signed_runtime_executable() {
        let exe = PathBuf::from(
            std::env::var_os("DASH_RUNTIME_STEAM_EXE").expect("set DASH_RUNTIME_STEAM_EXE"),
        );
        assert!(exe.is_absolute());
        let binary = verified_launch_binary(&exe).expect("expected the signed Valve runtime");
        assert!(binary.metadata().unwrap().len() > 0);
    }

    #[test]
    fn client_identity_changes_during_image_check_never_dispatch_to_a_different_owner() {
        let start = (701, OWNER as u32);
        assert_eq!(sampled_state(OWNER, start, start), Ok(State::Ready));
        assert_eq!(sampled_state(OWNER, start, (702, start.1)), Err(CHANGED));
        for other in [0, u32::MAX, start.1 + 1] {
            let switch = (701, other);
            assert_eq!(sampled_state(OWNER, start, switch), Ok(State::Connecting));
            assert_eq!(sampled_state(OWNER, switch, start), Ok(State::Connecting));
            let mut snapshots = [start, switch].into_iter();
            let handoff = checked_claim(
                || sampled_state(OWNER, start, snapshots.next().unwrap()),
                || true,
            );
            assert_eq!(handoff, Err(TIMEOUT));
        }
    }

    #[test]
    fn client_identity_needs_live_windows_process_and_current_account() {
        assert_eq!(state(false, 18, OWNER), State::Closed);
        assert_eq!(state(true, 0, OWNER), State::Connecting);
        assert_eq!(state(true, u32::MAX, OWNER), State::Connecting);
        assert_eq!(state(true, 19, OWNER), State::DifferentUser);
        assert_eq!(state(true, 18, OWNER), State::Ready);
        let exe = std::env::current_exe().unwrap();
        assert!(running(std::process::id(), &exe));
        assert!(!running(
            std::process::id(),
            Path::new(r"C:\wrong\steam.exe")
        ));
    }

    #[test]
    fn every_steam_game_requires_a_live_bound_client() {
        assert_eq!(connection(None), Connection::Required);
        let binding = connection(Some(98));
        assert_eq!(binding, Connection::Attached(98));
        assert!(matches!(test_client(DEADLOCK).prepare_handoff(true), Err(CHANGED)));
        assert_eq!(binding.check(true, 98), Ok(()));
        assert_eq!(binding.check(false, 98), Err(CHANGED));
        assert_eq!(binding.check(true, 99), Err(CHANGED));
    }

    #[test]
    fn handoff_stops_if_the_process_or_owner_changes_during_claim() {
        for (next, expected) in [
            (Err(CHANGED), Err(CHANGED)),
            (Ok(State::Connecting), Err(TIMEOUT)),
            (Ok(State::DifferentUser), Err(WRONG_USER)),
            (Ok(State::Ready), Ok(42)),
        ] {
            let mut responses = [Ok(State::Ready), next].into_iter();
            assert_eq!(checked_claim(|| responses.next().unwrap(), || 42), expected);
        }
        let refused: Result<(), _> = checked_claim(|| Err(CHANGED), || panic!("invalid owner"));
        assert_eq!(refused, Err(CHANGED));
    }

    #[test]
    fn a_personal_folder_or_a_stale_pid_never_authorizes_a_cold_start() {
        assert!(matches!(
            Client::for_launch(Some(Installation::disk(r"D:\Steam".into())), OWNER, DEADLOCK, true),
            Err(CHANGED)
        ));
        let mut client = test_client(DEADLOCK);
        client.private_install = false;
        client.connection = Connection::Required;
        for status in [State::Connecting, State::Closed, State::Ready] {
            assert_eq!(client.poll_state(status, 67), Err(CHANGED));
            assert_eq!(client.connection, Connection::Required);
        }
    }

    #[test]
    fn space_marine_handoff_leaves_publisher_cwd_to_steam() {
        let c = test_client(SPACE_MARINE);
        let cmd = c.launch_command("", None).unwrap();
        assert_eq!(cmd.get_current_dir(), Some(c.root()));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            ["-silent", "-applaunch", "2183900"]
        );
        assert!(c
            .launch_command(r"--cwd client_pc\root\bin\pc", None)
            .is_err());
        let cmd = c.launch_command("-fullscreen", None).unwrap();
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            ["-silent", "-applaunch", "2183900", "-fullscreen"]
        );
    }

    #[test]
    fn official_handoff_keeps_typed_options_without_shell_or_duplicate_launch() {
        let c = test_client(DEADLOCK);
        let cmd = c.launch_command("-windowed -w 1280", None).unwrap();
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                "-silent",
                "-applaunch",
                "1422450",
                "-windowed",
                "-w",
                "1280"
            ]
        );
        assert!(c.launch_command("-shutdown", None).is_err());
        assert!(c.launch_command("steam://run/200", None).is_err());
    }

    #[test]
    fn background_launch_never_adopts_an_unbound_personal_client_during_startup() {
        let mut client = test_client(DEADLOCK);
        client.private_install = false;
        client.connection = Connection::Starting;
        for (status, pid) in [
            (State::Closed, 0), (State::Connecting, 443),
            (State::DifferentUser, 443), (State::Ready, 443),
        ] {
            assert_eq!(client.poll_state(status, pid), Err(CHANGED));
            assert_eq!(client.connection, Connection::Starting);
            assert!(!client.started_by_dash());
            assert!(!client.started_on_hidden_desktop());
            assert_eq!(client.spawned_pid, None);
        }
    }

    #[test]
    fn a_background_start_waits_for_the_selected_account() {
        let mut client = test_client(DEADLOCK);
        client.connection = Connection::Starting;
        assert_eq!(client.poll_state(State::Closed, 0), Ok(ReadyState::Waiting));
        assert_eq!(client.poll_state(State::Connecting, 443), Ok(ReadyState::Waiting));
        assert_eq!(client.poll_state(State::DifferentUser, 443), Err(WRONG_USER));
        assert_eq!(client.connection, Connection::Starting);
        assert_eq!(client.poll_state(State::Ready, 443), Ok(ReadyState::Ready));
        assert_eq!(client.connection, Connection::Attached(443));
        assert!(client.connection.check(true, 444).is_err());
        assert!(client.connection.check(false, 443).is_err());
        assert!(!client.started_by_dash());
        assert_eq!(client.spawned_pid, None);
    }

    #[test]
    fn launch_ignores_a_stale_pid_only_on_a_stable_empty_client_snapshot() {
        assert!(!may_write(371, 371, Some(false)));
        assert!(may_write(371, 372, Some(false)));
        assert!(may_write(371, 371, None));
        assert!(may_write(371, 371, Some(true)));
    }

    #[test]
    fn game_writer_rechecks_steam_before_ignoring_a_recycled_pid() {
        let candidate = |path: Option<&str>, clients: Option<bool>, current| {
            game_writer_candidate(
                371,
                |pid| match pid {
                    371 => Some(true),
                    0 => clients,
                    _ => unreachable!(),
                },
                |_| path.map(str::to_owned),
                || current,
            )
        };
        let unrelated = Some(r"C:\Windows\notepad.exe");
        assert_eq!(candidate(unrelated, Some(false), 371), Some(0));
        assert_eq!(candidate(unrelated, Some(true), 371), None);
        assert_eq!(candidate(unrelated, None, 371), None);
        assert_eq!(candidate(unrelated, Some(false), 372), None);
        assert_eq!(candidate(None, Some(false), 371), None);
        assert_eq!(candidate(Some("notepad.exe"), Some(false), 371), None);
        let cmd = Some(r"C:\Tools\STEAMCMD.EXE");
        let steam = Some(r"C:\Steam\Steam.exe");
        assert_eq!(candidate(cmd, Some(false), 371), None);
        assert_eq!(candidate(steam, Some(true), 371), Some(371));
    }

    #[test]
    fn startup_exit_needs_consecutive_empty_snapshots_and_never_relaunches() {
        let start = Instant::now();
        for hidden in [true, false] {
            let mut client = test_client(DEADLOCK);
            client.private_install = hidden;
            if hidden {
                client.exe = crate::native::steam_runtime::managed_root().join("steam.exe");
            }
            client.connection = Connection::Starting;
            client.started_by_dash = true;
            client.spawned_pid = Some(51);
            let empty = |spawned| {
                assert_eq!(spawned, 51);
                (Some(false), 49)
            };
            for seconds in 0..RESTART_GRACE.as_secs() {
                let now = start + Duration::from_secs(seconds);
                assert_eq!(
                    client.wait_for_startup(now, 49, false, true, empty),
                    Ok(ReadyState::Waiting)
                );
            }
            assert_eq!(
                client.wait_for_startup(start + RESTART_GRACE, 49, false, true, empty),
                Err(CHANGED)
            );
            assert_eq!(client.connection, Connection::Starting);
            assert_eq!(client.spawned_pid, Some(51));
            assert_eq!(client.started_by_dash(), hidden);
        }
    }

    #[test]
    fn startup_exit_discards_gaps_on_updates_restarts_and_uncertain_snapshots() {
        let start = Instant::now();
        let mut client = test_client(DEADLOCK);
        client.connection = Connection::Starting;
        client.started_by_dash = true;
        client.spawned_pid = Some(51);
        for (updating, missing, writers, after) in [
            (true, true, None, 0),
            (false, false, None, 0),
            (false, true, Some(true), 0),
            (false, true, None, 0),
            (false, true, Some(false), 52),
        ] {
            let now = start + RESTART_GRACE;
            client.startup_gap = Some(StartupGap {
                registry_pid: 0,
                since: start,
                last: now - Duration::from_secs(1),
            });
            let result = client.wait_for_startup(now, 0, updating, missing, |_| {
                assert!(missing && !updating);
                (writers, after)
            });
            assert_eq!(
                result,
                Ok(if updating {
                    ReadyState::Updating
                } else {
                    ReadyState::Waiting
                })
            );
            assert!(client.startup_gap.is_none());
        }
        for (seconds, pid) in [(0, 0), (12, 0), (13, 52)] {
            let now = start + Duration::from_secs(seconds);
            assert_eq!(
                client.wait_for_startup(now, pid, false, true, |_| (Some(false), pid)),
                Ok(ReadyState::Waiting)
            );
            assert_eq!(client.startup_gap.as_ref().unwrap().since, now);
        }
        assert_eq!(client.poll_state(State::Ready, 52), Ok(ReadyState::Ready));
        assert!(client.startup_gap.is_none());
        assert_eq!(client.connection, Connection::Attached(52));
        assert_eq!(client.spawned_pid, Some(51));
    }

    #[test]
    fn updated_client_preempts_setup_only_after_a_successful_live_probe() {
        let root = PathBuf::from(r"D:\DASH\steam-runtime");
        let selected = missing_runtime(false, || Ok(Some(Installation::disk(root.clone()))));
        assert!(matches!(selected, Ok(Preparation::Ready(Some(Installation(path, _)))) if path == root));
        assert!(matches!(missing_runtime(false, || Err(CHANGED)), Err(CHANGED)));
        assert!(matches!(
            missing_runtime(false, || Ok(None)),
            Ok(Preparation::Setup { updating: false })
        ));
        assert!(matches!(
            missing_runtime(true, || panic!("publication is already in progress")),
            Ok(Preparation::Setup { updating: false })
        ));
    }

    #[test]
    fn an_active_session_needs_no_setup_but_registration_alone_is_insufficient() {
        for pending in [false, true] {
            for update in [false, true] {
                let root = PathBuf::from(r"D:\Steam");
                let pin = live::Live::Borrowed {
                    pid: 34,
                    user: 57,
                    process: tempfile::tempfile().unwrap().into(),
                    _binary: tempfile::tempfile().unwrap(),
                };
                let selected = select_runtime(Some(Installation(root.clone(), Some(pin))), pending, update, || {
                    panic!("must not bootstrap a second client")
                });
                assert!(matches!(selected, Ok(Preparation::Ready(Some(Installation(r, Some(_))))) if r == root));
                assert!(matches!(
                    select_runtime(Some(Installation::disk(root)), pending, update, || Ok(())),
                    Err(CHANGED)
                ));
                assert!(matches!(
                    select_runtime(None, pending, update, || Err("blocked")),
                    Err("blocked")
                ));
            }
        }
    }

    #[test]
    fn cold_start_rechecks_the_installed_game_and_recovers_a_missing_library() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("managed");
        let apps = temp.path().join("Games/steamapps");
        let game = apps.join("common/Game");
        let index = root.join("steamapps/libraryfolders.vdf");
        let manifest = apps.join("appmanifest_42.acf");
        fs::create_dir_all(&game).unwrap();
        fs::create_dir_all(index.parent().unwrap()).unwrap();
        let mut client = test_client(42);
        client.exe = root.join("steam.exe");
        client.connection = Connection::Required;
        client.set_installed_game(game, "17".into());
        let valid = "\"AppState\"\n{\n\"appid\" \"42\"\n\"installdir\" \"Game\"\n\"StateFlags\" \"6\"\n\"buildid\" \"17\"\n}";
        for invalid in [valid.replace("42", "43"), valid.replace("Game", "Old"), valid.replace("17", "18")] {
            fs::write(&manifest, invalid).unwrap();
            assert!(client.register_installed_game().is_err());
            assert!(!index.exists());
        }
        fs::write(&manifest, valid).unwrap();
        fs::write(&index, r#""other" "keep""#).unwrap();
        client.register_installed_game().unwrap();
        assert_eq!(fs::read_to_string(&index).unwrap(), r#""other" "keep""#);
        assert!(!root.join("config/libraryfolders.vdf").exists());
        fs::remove_file(&index).unwrap();
        client.register_installed_game().unwrap();
        assert!(index.is_file());
        assert!(root.join("config/libraryfolders.vdf").is_file());
    }

    #[test]
    fn shutdown_requires_ownership_and_the_original_pid() {
        assert!(!owns_active_process(None, 112, true));
        assert!(!owns_active_process(Some(0), 0, true));
        assert!(!owns_active_process(Some(112), 113, true));
        assert!(!owns_active_process(Some(112), 112, false));
        assert!(owns_active_process(Some(112), 112, true));
    }

    #[test]
    fn shutdown_exclusion_follows_the_detached_plan_and_requires_the_live_handle() {
        let root = Path::new(r"D:\DASH\steam-runtime");
        let mut state = SessionState::default();
        state.spawned(root, 112);
        let mut plan = state.take_idle_owned().unwrap();
        assert_eq!(state.spawned_pid, None);
        assert_eq!(plan.shutdown_target(root, |pid| pid == 112), Ok(112));
        assert_eq!(plan.shutdown_target(root, |_| false), Err(CHANGED));
        assert_eq!(plan.shutdown_target(Path::new(r"D:\Steam"), |_| true), Err(CHANGED));
        plan.shutdown_hidden = false;
        assert_eq!(plan.shutdown_target(root, |_| true), Err(CHANGED));
    }

    #[test]
    fn start_command_uses_minimal_flags() {
        let c = test_client(DEADLOCK);
        assert_eq!(c.start_args(), Ok(MINIMAL_START_ARGS));
        let mut shared = test_client(DEADLOCK);
        shared.private_install = false;
        assert_eq!(shared.start_args(), Err(CHANGED));
        assert_eq!(shared.startup_env(), NO_OVERLAY_ENV);
        // An IPC relay must not pretend to reconfigure a warm client.
        assert!(shared.launch_command("", None).is_err());
        shared.suppress_steam_overlay = false;
        assert!(shared.startup_env().is_empty());
        shared.started_by_dash = true;
        assert!(!shared.started_by_dash());
    }

    #[test]
    fn quote_win_arg_handles_spaces_quotes_and_backslashes() {
        assert_eq!(quote_win_arg("-silent"), "-silent");
        assert_eq!(
            quote_win_arg(r"C:\Program Files (x86)\Steam\steam.exe"),
            r#""C:\Program Files (x86)\Steam\steam.exe""#
        );
        assert_eq!(quote_win_arg(r#"a"b\"#), r#""a\"b\\""#);
    }

    #[test]
    fn webhelper_matcher_is_scoped_to_steam_root() {
        let root = Path::new(r"C:\Program Files (x86)\Steam");
        assert!(webhelper_in_root(
            r"c:\program files (x86)\steam\bin\cef\cef.win64\steamwebhelper.exe",
            root
        ));
        assert!(!webhelper_in_root(r"C:\Other\steamwebhelper.exe", root));
        assert!(!webhelper_in_root(
            r"C:\Program Files (x86)\Steam-Fake\steamwebhelper.exe",
            root
        ));
    }

    #[test]
    fn unowned_client_is_never_frozen_or_shutdown() {
        let mut s = SessionState::default();
        let generation = s.register(1);
        assert_eq!(s.freeze_once(generation, [101], |_| unreachable!()), 0);
        let plan = s.unregister(1, true).unwrap();
        assert!(plan.resume_pids.is_empty());
        assert!(plan.shutdown_root.is_none());
        assert!(s.unregister(1, true).is_none());
    }

    #[test]
    fn quit_grace_tracks_real_jobs_and_never_renews_a_stalled_shutdown() {
        let start = Instant::now();
        let limit = crate::instance::SHUTDOWN_GRACE;
        let mut jobs = Finishing::default();
        assert!(!jobs.pending(start, limit));
        let first = jobs.begin(start);
        assert!(jobs.pending(start, limit));
        // A delayed content return at +12s can still prove no storage on
        // the last sample. Keep the existing watcher through Steam's reply.
        let stable = start + Duration::from_secs(12 + 8);
        let sent = stable + Duration::from_secs(3 + 2);
        assert!(jobs.pending(sent + SHUTDOWN_TIMEOUT, limit));
        assert!(!jobs.pending(start + limit, limit));
        let second = jobs.begin(start + Duration::from_secs(1));
        assert!(jobs.pending(start + limit, limit));
        drop(first);
        assert!(jobs.pending(start + limit, limit));
        drop(second);
        assert!(!jobs.pending(start + limit, limit));
        let current = jobs.begin(start + limit);
        assert_eq!(jobs.0.len(), 1);
        drop(current);
        assert!(!jobs.pending(start + limit, limit));
    }

    #[test]
    fn only_last_watcher_ends_the_session_and_freezes_are_balanced() {
        let root = Path::new(r"C:\Steam");
        let mut s = SessionState::default();
        s.spawned(root, 4242);
        let generation = s.register(1);
        assert_eq!(s.register(2), generation);
        assert_eq!(s.freeze_once(generation, [201, 202], |pid| pid == 201), 1);
        assert_eq!(
            s.freeze_once(generation, [201, 202], |pid| {
                assert_eq!(pid, 202);
                true
            }),
            1
        );
        // Unknown, repeated or late completions cannot release audio or desktop.
        assert!(s.unregister(99, true).is_none());
        assert!(s.unregister(1, true).is_none());
        assert!(s.unregister(1, true).is_none());
        assert!(s.take_idle_owned().is_none());
        let plan = s.unregister(2, true).unwrap();
        assert_eq!(plan.resume_pids, vec![201, 202]);
        assert_eq!(plan.shutdown_root.as_deref(), Some(root));
        assert_eq!(plan.spawned_pid, Some(4242));
        assert!(plan.shutdown_hidden && plan.close_desktop);
        s.spawned(root, 4545);
        assert_ne!(s.register(3), generation);
        assert!(s.unregister(2, true).is_none());
        assert_eq!(s.freeze_once(generation, [203], |_| unreachable!()), 0);
        assert!(s.on_exit(true).shutdown_root.is_none());
    }

    #[test]
    fn retirement_finishes_only_after_the_original_handle_signals_exit() {
        let root = Path::new(r"C:\Dash\Steam");
        let mut state = SessionState::default();
        state.spawned(root, 51);
        let plan = state.take_idle_owned().unwrap();
        state.keep_child(plan, true);
        assert!(state.finish_retirement(|_, _| false).unwrap().is_none());
        assert!(state.retiring && state.owned_by_dash);
        let completed = state.finish_retirement(|_, pid| pid == 51).unwrap().unwrap();
        assert_eq!(completed.spawned_pid, Some(51));
        assert!(!state.retiring && !state.owned_by_dash);
        state.spawned(root, 52);
        assert!(state.finish_retirement(|_, _| unreachable!()).unwrap().is_none());
        assert_eq!(state.spawned_pid, Some(52));
    }

    #[test]
    fn managed_shutdown_keeps_ownership_until_exit_and_cancels_stale_plans() {
        let root = Path::new(r"C:\Dash\Steam");
        let mut s = SessionState::default();
        s.spawned(root, 51);
        let gen = s.register(1);
        s.freeze_once(gen, [302], |_| true);
        let mut plan = s.unregister(1, true).unwrap();
        plan.idle_epoch = Some(8);
        assert!(plan.permitted(8));
        assert!(!plan.permitted(9));
        s.keep_child(plan, false);
        assert!(s.frozen_pids.is_empty());
        assert!(!s.can_freeze(gen));
        assert!(s.hidden_desktop && s.owned_by_dash);
        let retry = s.take_idle_owned().unwrap();
        assert_eq!(retry.spawned_pid, Some(51));
        assert!(retry.permitted(9));
        s.keep_child(retry, true);
        assert!(s.take_idle_owned().is_none());
        assert!(s.retiring);
        s.spawned(root, 52);
        assert!(!s.retiring);
        let late = s.take_idle_owned().unwrap();
        s.spawned(root, 53);
        s.keep_child(late, true);
        assert_eq!(s.spawned_pid, Some(53));
        assert!(!s.retiring);
    }

    #[test]
    fn canceled_start_and_warm_idle_client_release_only_when_idle() {
        let root = Path::new(r"C:\Steam");
        let mut s = SessionState::default();
        s.spawned(root, 5111);
        let busy = s.on_exit(false);
        assert!(!busy.close_desktop && busy.shutdown_root.is_none());
        assert_eq!(s.take_idle_owned().unwrap().spawned_pid, Some(5111));
        assert!(s.take_idle_owned().is_none());
        s.spawned(root, 5151);
        let g = s.register(1);
        s.freeze_once(g, [301], |_| true);
        let plan = s.unregister(1, false).unwrap();
        assert_eq!(plan.resume_pids, vec![301]);
        assert!(plan.shutdown_root.is_none());
        assert!(s.unregister(1, true).is_none());
        let exit_plan = s.on_exit(true);
        assert_eq!(exit_plan.shutdown_root.as_deref(), Some(root));
        assert_eq!(exit_plan.spawned_pid, Some(5151));
        assert!(exit_plan.shutdown_hidden && exit_plan.close_desktop);
    }

    #[test]
    fn original_background_process_does_not_wait_for_a_window() {
        let mut client = test_client(DEADLOCK);
        client.started_by_dash = true;
        client.started_on_hidden_desktop = true;
        client.spawned_pid = Some(3010);
        client.connection = Connection::Starting;
        assert_eq!(
            client.attach_ready(3010, Instant::now(), |_| panic!("already bound"), || unreachable!()),
            Ok(ReadyState::Ready)
        );
        assert!(client.started_on_hidden_desktop());
        assert_eq!(client.connection, Connection::Attached(3010));
    }

    #[test]
    fn updater_cannot_transfer_hidden_status_to_an_unverified_desktop() {
        let mut client = test_client(DEADLOCK);
        client.started_by_dash = true;
        client.started_on_hidden_desktop = true;
        client.spawned_pid = Some(3010);
        client.connection = Connection::Starting;
        let start = Instant::now();
        for sec in 0..RESTART_GRACE.as_secs() {
            assert_eq!(
                client.attach_ready(3011, start + Duration::from_secs(sec), |_| false, || unreachable!()),
                Ok(ReadyState::Waiting)
            );
            assert_eq!(client.connection, Connection::Starting);
        }
        assert_eq!(
            client.attach_ready(3011, start + RESTART_GRACE, |_| false, || unreachable!()),
            Err(CHANGED)
        );
        assert_eq!(client.connection, Connection::Starting);
        assert_eq!(client.spawned_pid, Some(3010));
    }

    #[test]
    fn overlapping_updater_only_waits_for_the_original_child_and_same_owner() {
        let mut client = test_client(DEADLOCK);
        client.started_on_hidden_desktop = true;
        client.spawned_pid = Some(3010);
        for status in [State::Connecting, State::Ready] {
            assert!(client.updater_overlap(status, 3011, |_| Some(3010)));
            assert!(!client.updater_overlap(status, 3011, |_| None));
            assert!(!client.updater_overlap(status, 3011, |_| Some(3012)));
        }
        assert!(!client.updater_overlap(State::DifferentUser, 3011, |_| unreachable!()));
    }

    #[test]
    fn updater_replacement_cannot_inherit_shutdown_permission() {
        let mut client = test_client(DEADLOCK);
        client.started_by_dash = true;
        client.started_on_hidden_desktop = true;
        client.spawned_pid = Some(3010);
        client.connection = Connection::Starting;
        let now = Instant::now();
        assert_eq!(
            client.attach_ready(3011, now, |_| false, || unreachable!()),
            Ok(ReadyState::Waiting)
        );
        let root = client.root().to_path_buf();
        let pin = |pid, user| Ok(Some(Installation(root.clone(), Some(live::Live::Updated {
            pid,
            user,
            generation: 1,
            process: tempfile::tempfile().unwrap().into(),
            _binary: tempfile::tempfile().unwrap(),
            _setup: tempfile::tempfile().unwrap(),
        }))));
        assert_eq!(client.attach_ready(3011, now, |_| true, || Ok(None)), Err(CHANGED));
        assert_eq!(
            client.attach_ready(3011, now, |_| true, || pin(3012, OWNER as u32)), Err(CHANGED)
        );
        assert_eq!(
            client.attach_ready(3011, now, |_| true, || pin(3011, 21)), Err(WRONG_USER)
        );
        assert!(matches!(
            client.attach_ready(3011, now + Duration::from_secs(1), |pid| pid == 3011,
                || pin(3011, OWNER as u32)),
            Ok(ReadyState::Ready)
        ));
        assert_eq!(client.connection, Connection::Attached(3011));
        assert!(!owns_active_process(client.spawned_pid, 3011, true));
        assert!(client.reuse_only());
        assert!(!client.started_by_dash());
        assert!(client.start_args().is_err());
    }

    #[test]
    fn launch_waits_for_an_in_progress_shutdown() {
        use futures_util::FutureExt;
        let old = try_launch_permit().unwrap();
        assert!(try_launch_permit().is_none());
        assert!(launch_permit().now_or_never().is_none());
        drop(old);
        assert!(launch_permit().now_or_never().is_some());
    }

    #[test]
    fn private_runtime_cache_ignores_only_identifiably_separate_writers() {
        let root = Path::new(r"D:\DASH\steam-runtime");
        let busy = |image: &str| writer_may_use_root(root, Some(Path::new(image)));
        assert!(busy("d:/dash/steam-runtime/steam.exe"));
        assert!(busy(r"\\?\D:\Dash\Steam-Runtime\steamcmd.exe"));
        assert!(busy("steam.exe"));
        assert!(writer_may_use_root(root, None));
        assert!(!busy(r"D:\Steam\steam.exe"));
        assert!(!busy(r"D:\DASH\steam-runtime-repair\steam.exe"));
    }

    #[test]
    fn clear_steam_cache_preserves_client_binaries_and_games() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for dir in [
            r"appcache\httpcache\sub",
            r"config\htmlcache",
            "logs",
            "dumps",
            "bin",
            "package",
            "steamapps",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join(r"appcache\httpcache\sub\a.bin"), vec![1u8; 64]).unwrap();
        fs::write(root.join(r"config\htmlcache\b.bin"), vec![2u8; 32]).unwrap();
        fs::write(root.join(r"logs\c.log"), vec![3u8; 16]).unwrap();
        fs::write(root.join(r"dumps\d.dmp"), vec![4u8; 8]).unwrap();
        fs::write(root.join(r"config\loginusers.vdf"), b"keep").unwrap();
        fs::write(root.join(r"bin\keep.dll"), b"keep").unwrap();
        fs::write(root.join(r"package\keep.zip"), b"keep").unwrap();
        fs::write(root.join(r"steamapps\appmanifest_1.acf"), b"keep").unwrap();

        let freed = clear_steam_cache_in(root).unwrap();
        assert_eq!(freed, 64 + 32 + 16 + 8);
        assert!(root.join(r"config\loginusers.vdf").is_file());
        assert!(root.join(r"bin\keep.dll").is_file());
        assert!(root.join(r"package\keep.zip").is_file());
        assert!(root.join(r"steamapps\appmanifest_1.acf").is_file());
        assert!(!root.join(r"appcache\httpcache\sub\a.bin").exists());
        assert!(!root.join(r"config\htmlcache\b.bin").exists());
        assert!(!root.join(r"logs\c.log").exists());
        assert!(!root.join(r"dumps\d.dmp").exists());
    }

    #[test]
    fn take_idle_owned_switches_only_when_dash_owns_an_idle_steam() {
        let root = Path::new(r"C:\Steam");
        // User-opened Steam is never shut down automatically to switch accounts.
        let mut s = SessionState::default();
        s.register(1);
        let _ = s.unregister(1, false);
        assert!(s.take_idle_owned().is_none());

        // Active game blocks account switching.
        let mut s = SessionState::default();
        s.spawned(root, 777);
        let g = s.register(1);
        s.freeze_once(g, [401], |_| true);
        assert!(s.take_idle_owned().is_none());

        // Idle DASH-owned Steam can be cleanly shut down so the next account logs in.
        let _ = s.unregister(1, false);
        let plan = s.take_idle_owned().expect("idle owned shutdown plan");
        assert_eq!(plan.shutdown_root.as_deref(), Some(root));
        assert_eq!(plan.spawned_pid, Some(777));
        assert!(plan.shutdown_hidden);
        assert!(plan.close_desktop);
        assert!(s.take_idle_owned().is_none());
    }
}
