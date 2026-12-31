//! Windows interfaces used by the launcher. No command lines or shell interpolation for URIs.
pub(crate) mod activity_index;
mod game_activity;
mod retry;
pub(crate) use game_activity::GameActivity;
pub(crate) mod steam_audio;
pub(crate) mod steam_client;
pub(crate) mod steam_runtime;
use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Networking::WinHttp::*, Storage::FileSystem::GetDiskFreeSpaceExW, System::Registry::*,
    UI::Shell::ShellExecuteW,
};

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
fn string(data: &[u16]) -> String {
    String::from_utf16_lossy(&data[..data.iter().position(|v| *v == 0).unwrap_or(data.len())])
}
fn registry(key: &str, field: &str, dword: bool) -> Option<Vec<u16>> {
    let mut buffer = vec![0u16; 2048];
    let mut len = 4096;
    let flags = if dword {
        RRF_RT_REG_DWORD
    } else {
        RRF_RT_REG_SZ
    };
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(field).as_ptr(),
            flags,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut len,
        )
    };
    (status == 0).then_some(buffer)
}
pub fn number(folder: &str, field: &str) -> u32 {
    registry(folder, field, true)
        .map(|w| w[0] as u32 + (u32::from(w[1]) << 16))
        .unwrap_or_default()
}
#[cfg(test)]
pub fn steam_game() -> u32 {
    steam_activity().0
}
pub fn steam_activity() -> (u32, u32) {
    let id = number(r"Software\Valve\Steam", "RunningAppID");
    if id != 0
        && id != u32::MAX
        && number(&format!(r"Software\Valve\Steam\Apps\{id}"), "Running") != 0
    {
        let user = number(r"Software\Valve\Steam\ActiveProcess", "ActiveUser");
        if user != 0 && user != u32::MAX {
            return (id, user);
        }
    }
    (0, 0)
}
pub fn windows_country() -> Option<String> {
    registry(r"Control Panel\International\Geo", "Name", false).map(|w| string(&w))
}
pub(crate) fn registered_steam_folder() -> Option<PathBuf> {
    registry(r"Software\Valve\Steam", "SteamPath", false)
        .map(|s| PathBuf::from(string(&s)))
        .filter(|root| root.is_absolute())
}
pub fn steam_folder() -> PathBuf {
    registered_steam_folder().unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("ProgramFiles(x86)").unwrap_or_default()).join("Steam")
    })
}
pub fn capacity(letter: char) -> Option<(u64, u64)> {
    let (mut total, mut available) = (0, 0);
    // Both figures must describe the caller's quota, not all users' free space.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide(format!("{letter}:\\")).as_ptr(),
            &mut available,
            &mut total,
            null_mut(),
        )
    };
    (ok != 0 && total > 0).then_some((total, available))
}
pub fn log(event: &str) {
    use std::io::Write;
    // Simulated network and account failures must not pollute a real
    // installation's diagnostics (or rotate its log).
    if cfg!(any(test, feature = "previews")) {
        return;
    }
    let dir = crate::library::data_path();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("dash.log");
    if path.metadata().is_ok_and(|m| m.len() > 1024 * 1024) {
        let _ = std::fs::rename(&path, dir.join("dash.old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(
            f,
            "{} {} {}",
            crate::library::now(),
            env!("CARGO_PKG_VERSION"),
            event
        );
    }
}
pub fn web_link(target: &str) -> bool {
    !target.contains(['\0', '"', '\r', '\n'])
        && target.starts_with("https://")
        && url::Url::parse(target).is_ok_and(|url| {
            url.scheme() == "https"
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
}
pub fn open(target: &str) -> bool {
    if !web_link(target) {
        return false;
    }
    shell_open(target)
}

// Steamworks delivers GameLobbyJoinRequested to running games through
// their own client. This is a separate, explicitly labelled user action.
// Never activate a protocol for an idle Steam client or a different account.
pub(crate) fn join_running(owner: u64, peer: u64, lobby: dash_cm::Lobby) -> Result<(), &'static str> {
    if cfg!(any(test, feature = "previews"))
        || !dash_cm::is_person(owner)
        || !dash_cm::is_person(peer)
        || steam_activity() != (lobby.app, owner as u32)
    {
        return Err("Игра или аккаунт Steam изменились. Проверьте приглашение.");
    }
    steam_client::join_running(owner, peer, lobby)
}

fn shell_open(target: &str) -> bool {
    let status = unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            wide(target).as_ptr(),
            null(),
            null(),
            1,
        ) as isize
    };
    if status <= 32 {
        log(&format!("Shell activation failed code={status}"));
    }
    status > 32
}

pub fn folder(dir: &Path) -> bool {
    if !dir.is_absolute() || !dir.is_dir() {
        return false;
    }
    unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            wide(dir).as_ptr(),
            null(),
            null(),
            1,
        ) as isize
            > 32
    }
}
pub(crate) fn process_running(exe_name: &str) -> bool {
    #[cfg(any(test, feature = "previews"))]
    {
        let _ = exe_name;
        false
    }
    #[cfg(not(any(test, feature = "previews")))]
    {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
            System::Diagnostics::ToolHelp::*,
        };
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return false;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of_val(&entry) as u32;
            let mut found = false;
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&n| n == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    if name.eq_ignore_ascii_case(exe_name) {
                        found = true;
                        break;
                    }
                    if Process32NextW(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
            found
        }
    }
}

pub fn active(dir: &Path) -> bool {
    active_any(&[dir])
}

pub(crate) fn active_any(dirs: &[&Path]) -> bool {
    let roots: Vec<_> = dirs.iter().filter_map(|dir| activity_index::normalized(dir)).collect();
    !roots.is_empty() && any_process_image(|_, path| {
        activity_index::image_path(path).is_some_and(|image| {
            roots.iter().any(|dir| image.starts_with(dir) && image.as_ref() != dir.as_path())
        })
    })
}

fn process_image(pid: u32, watch: bool) -> Option<(std::os::windows::io::OwnedHandle, String)> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE,
    };
    let access = PROCESS_QUERY_LIMITED_INFORMATION | if watch { PROCESS_SYNCHRONIZE } else { 0 };
    let raw = unsafe { OpenProcess(access, 0, pid) };
    if raw.is_null() {
        return None;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut name = [0u16; 2048];
    let mut len = name.len() as u32;
    let mut long;
    let units = if unsafe { QueryFullProcessImageNameW(raw, 0, name.as_mut_ptr(), &mut len) } != 0 {
        &name[..len as usize]
    } else {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_INSUFFICIENT_BUFFER};
        if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
        long = vec![0u16; 32768];
        len = long.len() as u32;
        if unsafe { QueryFullProcessImageNameW(raw, 0, long.as_mut_ptr(), &mut len) } == 0 {
            return None;
        }
        &long[..len as usize]
    };
    let path = String::from_utf16_lossy(units).to_lowercase();
    Some((process, path))
}

fn any_process_image(matches: impl FnMut(u32, &str) -> bool) -> bool {
    any_process_image_if(|_| true, matches)
}

fn any_process_image_if(
    mut candidate: impl FnMut(&[u16]) -> bool,
    mut matches: impl FnMut(u32, &str) -> bool,
) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::*,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut next = Process32FirstW(snap, &mut entry);
        let mut found = false;
        while next != 0 {
            if candidate(&entry.szExeFile) {
                if let Some((_handle, path)) = process_image(entry.th32ProcessID, false) {
                    if matches(entry.th32ProcessID, &path) {
                        found = true;
                        break;
                    }
                }
            }
            next = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
        found
    }
}

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}
fn steam_api_key() -> Option<String> {
    std::env::var("DASH_STEAM_WEB_API_KEY")
        .ok()
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
pub fn steam_api_ready() -> bool {
    steam_api_key().is_some()
}

/// HTTPS only, on a background worker. Keep the optional API key out of URLs, logs and redirects.
pub fn fetch(host: &str, path: &str, auth: bool) -> Option<Vec<u8>> {
    retry::get(host, path, auth, |temporary| {
        fetch_once(host, path, auth, None, |_| {}, temporary)
    })
}
pub fn store_header(path: &str) -> Option<String> {
    let head = fetch_progress("store.steampowered.com", path, false, Some(65536), |_| {})?;
    Some(String::from_utf8_lossy(&head).into_owned())
}
// Set options before publishing the session. Each request owns its connection.
fn http_session() -> Handle {
    unsafe {
        let agent = Handle(WinHttpOpen(
            wide(concat!("DashLauncher/", env!("CARGO_PKG_VERSION"))).as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ));
        if !agent.0.is_null() {
            WinHttpSetTimeouts(agent.0, 3500, 3500, 5000, 7000);
        }
        agent
    }
}
// The anonymous pool belongs to the process. Calling WinHttpCloseHandle from a
// thread-local destructor during Windows process detach can deadlock on the loader lock.
// SAFETY: WinHttpConnect supports simultaneous calls on the same session. Only this
// sealed handle is shared, never a request, credentials or mutable options.
// https://learn.microsoft.com/windows/win32/winhttp/concurrency-in-winhttp
struct PublicSession(Handle);
unsafe impl Send for PublicSession {}
unsafe impl Sync for PublicSession {}

fn public_session(host: &str) -> Option<&'static Handle> {
    static POOL: std::sync::OnceLock<PublicSession> = std::sync::OnceLock::new();
    static EPIC: std::sync::OnceLock<PublicSession> = std::sync::OnceLock::new();
    // Steam discovery can issue many simultaneous catalog and image requests.
    // Keep Epic's initial layout and giveaways independent of that burst.
    let pool = if host == "store-site-backend-static.ak.epicgames.com" {
        &EPIC
    } else {
        &POOL
    };
    if let Some(session) = pool.get() {
        return Some(&session.0);
    }
    let agent = http_session();
    if agent.0.is_null() {
        return None;
    }
    Some(&pool.get_or_init(move || PublicSession(agent)).0)
}
static COMMUNITY_PAUSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// Retry-After can be a relative delay or an HTTP date in both clients.
pub(crate) fn retry_at(value: &str, now: u64) -> Option<u64> {
    let value = value.trim();
    if value.bytes().all(|b| b.is_ascii_digit()) {
        return now.checked_add(value.parse().ok()?);
    }
    chrono::DateTime::parse_from_rfc2822(value)
        .ok()?
        .timestamp()
        .try_into()
        .ok()
}

fn retry_deadline(request: &Handle, now: u64) -> Option<u64> {
    let mut buffer = [0u16; 64];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request.0, WINHTTP_QUERY_RETRY_AFTER, null(),
            buffer.as_mut_ptr().cast(), &mut bytes, null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    retry_at(&string(&buffer), now)
}

pub(crate) fn community_paused() -> bool {
    COMMUNITY_PAUSED.load(std::sync::atomic::Ordering::Relaxed) > crate::library::now()
}

pub(crate) const MAX_INSTALLER_BYTES: usize = 192 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 12 * 1024 * 1024;

pub fn fetch_progress(
    host: &str,
    path: &str,
    auth: bool,
    limit: Option<usize>,
    progress: impl FnMut(usize),
) -> Option<Vec<u8>> {
    fetch_once(host, path, auth, limit, progress, &mut false)
}
fn fetch_once(
    host: &str,
    path: &str,
    auth: bool,
    limit: Option<usize>,
    progress: impl FnMut(usize),
    temporary: &mut bool,
) -> Option<Vec<u8>> {
    if auth && host != "api.steampowered.com" {
        return None;
    }
    let headers = if auth {
        let key = steam_api_key()?;
        wide(format!("x-webapi-key: {key}\r\n"))
    } else {
        wide("")
    };
    unsafe {
        let community = host == "steamcommunity.com" && !auth;
        if community && community_paused() {
            return None;
        }
        let authenticated;
        let agent = if auth {
            authenticated = http_session();
            &authenticated
        } else {
            public_session(host)?
        };
        if agent.0.is_null() {
            return None;
        }
        let conn = Handle(WinHttpConnect(agent.0, wide(host).as_ptr(), 443, 0));
        if conn.0.is_null() {
            return None;
        }
        let req = Handle(WinHttpOpenRequest(
            conn.0,
            wide("GET").as_ptr(),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ));
        if req.0.is_null() {
            return None;
        }
        // The large, shared Epic layout can take more than seven seconds
        // to send its first bytes on a cold edge. This applies only to the
        // anonymous background catalog request, never login or game traffic.
        if !auth
            && host == "store-site-backend-static.ak.epicgames.com"
            && path.starts_with("/storefrontLayout?")
        {
            WinHttpSetTimeouts(req.0, 3500, 3500, 5000, 10500);
        }
        // Only release binaries follow the HTTPS redirect to GitHub's asset CDN.
        // WinHTTP defaults to refusing HTTPS -> HTTP redirects.
        let asset = host == "github.com" && path.starts_with("/goshkow/dash/releases/download/");
        let disabled = if asset {
            WINHTTP_DISABLE_COOKIES
        } else {
            WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES
        };
        if WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&disabled as *const u32).cast(),
            4,
        ) == 0
        {
            return None;
        }
        // Layouts and StoreBrowse documents can be several MB before gzip.
        // Leave binary downloads, authenticated requests and their byte counts alone.
        // WinHTTP negotiates and decodes the body. The cap below applies after decoding.
        if !auth
            && matches!(
                host,
                "store-site-backend-static.ak.epicgames.com"
                    | "store-content.ak.epicgames.com"
                    | "store.steampowered.com"
                    | "api.steampowered.com"
                    | "api.steamcmd.net"
            )
        {
            let codecs = WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE;
            let _ = WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_DECOMPRESSION,
                (&codecs as *const u32).cast(),
                4,
            );
        }
        if WinHttpSendRequest(
            req.0,
            headers.as_ptr(),
            (headers.len() - 1) as u32,
            null(),
            0,
            0,
            0,
        ) == 0
            || WinHttpReceiveResponse(req.0, null_mut()) == 0
        {
            *temporary = retry::transport(windows_sys::Win32::Foundation::GetLastError());
            return None;
        }
        let mut code = 0u32;
        let mut len = 4;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut code as *mut u32).cast(),
            &mut len,
            null_mut(),
        ) == 0
        {
            return None;
        }
        if code != 200 {
            *temporary = retry::status(code);
            if host.ends_with("steampowered.com") || host == "steamcommunity.com" {
                log(&format!("HTTP {host} status={code}"));
            }
            if community && matches!(code, 429 | 503) {
                let now = crate::library::now();
                COMMUNITY_PAUSED.fetch_max(
                    retry_deadline(&req, now).unwrap_or(now + 180),
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
            return None;
        }
        let max = if asset { MAX_INSTALLER_BYTES } else { MAX_RESPONSE_BYTES };
        read_response(max, limit, |buf| {
            let mut n = 0;
            if WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n) == 0 {
                *temporary = retry::transport(windows_sys::Win32::Foundation::GetLastError());
                return None;
            }
            Some(n as usize)
        }, progress)
    }
}

// A caller can request a prefix. A full response must fit, including when
// the server uses chunked transfer and announces no Content-Length.
fn read_response(
    max: usize,
    prefix: Option<usize>,
    mut read: impl FnMut(&mut [u8]) -> Option<usize>,
    mut progress: impl FnMut(usize),
) -> Option<Vec<u8>> {
    let cap = prefix.unwrap_or(max).min(max);
    let mut data = Vec::new();
    let mut buf = [0u8; 16384];
    while data.len() < cap {
        let room = buf.len().min(cap - data.len());
        let n = read(&mut buf[..room])?;
        if n == 0 {
            return Some(data);
        }
        if n > room {
            return None;
        }
        if data.capacity() - data.len() < n && data.capacity() > cap / 2 {
            data.try_reserve_exact(cap - data.len()).ok()?;
        }
        data.extend_from_slice(&buf[..n]);
        progress(data.len());
    }
    (prefix.is_some_and(|n| n <= max) || read(&mut buf[..1])? == 0).then_some(data)
}

#[test]
fn http_prefix_stops_exactly_and_full_response_detects_excess() {
    use std::io::Read;
    let mut input = &b"123456789"[..];
    let mut reported = Vec::new();
    let result = read_response(8, Some(7), |buf| {
        let count = buf.len().min(4);
        input.read(&mut buf[..count]).ok()
    }, |n| reported.push(n));
    assert_eq!(result.unwrap(), b"1234567");
    assert_eq!(reported, [4, 7]);
    assert_eq!(input, b"89");
    assert!(read_response(8, Some(0), |_| panic!(), |_| panic!()).unwrap().is_empty());
    for prefix in [None, Some(9)] {
        for size in [7, 8, 9] {
            let mut input = &b"123456789"[..size];
            let result = read_response(8, prefix, |buf| input.read(buf).ok(), |n| assert!(n <= 8));
            assert_eq!(result.map(|bytes| bytes.len()), (size <= 8).then_some(size));
        }
    }
    assert!(read_response(8, None, |_| None, |_| panic!()).is_none());
}

// Wall time of the Windows process before our Rust entry point. The monotonic
// timer starts in main, so a slow load of the executable would otherwise be
// attributed to library or window initialization by an external stopwatch.
pub(crate) fn report_process_start(entry: std::time::Instant) {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            SystemInformation::GetSystemTimePreciseAsFileTime,
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
    };
    let ticks = |v: FILETIME| ((v.dwHighDateTime as u64) << 32) | v.dwLowDateTime as u64;
    let (mut created, mut exit, mut kernel, mut user, mut now) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: all outputs are writable, distinct FILETIMEs. The process
    // pseudo-handle is local to this process and needs no CloseHandle.
    unsafe {
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        ) == 0
        {
            return;
        }
        GetSystemTimePreciseAsFileTime(&mut now);
    }
    if let Some(age) = ticks(now).checked_sub(ticks(created)) {
        let before = (age as u128 / 10).saturating_sub(entry.elapsed().as_micros());
        eprintln!("Before_main_us={before}");
    }
}
