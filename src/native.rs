//! Windows interfaces used by the launcher. No command lines or shell interpolation for URIs.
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
pub fn steam_game() -> u32 {
    let id = number(r"Software\Valve\Steam", "RunningAppID");
    if id != 0
        && id != u32::MAX
        && number(&format!(r"Software\Valve\Steam\Apps\{id}"), "Running") != 0
        && number(r"Software\Valve\Steam\ActiveProcess", "ActiveUser") != 0
    {
        id
    } else {
        0
    }
}
pub fn windows_country() -> Option<String> {
    registry(r"Control Panel\International\Geo", "Name", false).map(|w| string(&w))
}
pub fn steam_folder() -> PathBuf {
    registry(r"Software\Valve\Steam", "SteamPath", false)
        .map(|s| PathBuf::from(string(&s)))
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("ProgramFiles(x86)").unwrap_or_default()).join("Steam")
        })
}
pub fn capacity(letter: char) -> Option<(u64, u64)> {
    let (mut total, mut free) = (0, 0);
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide(format!("{letter}:\\")).as_ptr(),
            null_mut(),
            &mut total,
            &mut free,
        )
    };
    (ok != 0 && total > 0).then_some((total, free))
}
pub fn log(event: &str) {
    use std::io::Write;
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
pub fn open(target: &str) -> bool {
    open_uri(target, 1)
}
// Restore DASH only when the Steam library takes focus immediately after a
// user request. Never interfere with confirmation dialogs or a user switch.
fn launch_install(exe: &Path, args: &str) -> bool {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::{
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::*,
        },
    };
    unsafe {
        let before = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(before, &mut pid);
        let mut input = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        let watch = pid == std::process::id() && GetLastInputInfo(&mut input) != 0;
        let stamp = input.dwTime;
        let sent = ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            wide(exe).as_ptr(),
            wide(args).as_ptr(),
            null(),
            SW_HIDE,
        ) as isize
            > 32;
        if !sent || !watch {
            return sent;
        }
        let root = exe.parent().unwrap_or(exe).to_string_lossy().to_lowercase();
        for _ in 0..75 {
            std::thread::sleep(std::time::Duration::from_millis(32));
            if GetLastInputInfo(&mut input) == 0 || input.dwTime != stamp {
                break;
            }
            let win = GetForegroundWindow();
            if win == before || win.is_null() {
                continue;
            }
            let mut title = [0u16; 64];
            GetWindowTextW(win, title.as_mut_ptr(), 64);
            if string(&title) != "Steam" {
                break;
            }
            GetWindowThreadProcessId(win, &mut pid);
            let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if proc.is_null() {
                break;
            }
            let mut buffer = [0u16; 1024];
            let mut len = buffer.len() as u32;
            let ok = QueryFullProcessImageNameW(proc, 0, buffer.as_mut_ptr(), &mut len);
            CloseHandle(proc);
            let path = PathBuf::from(string(&buffer).to_lowercase());
            if ok != 0
                && path.starts_with(&root)
                && matches!(
                    path.file_name().and_then(|v| v.to_str()),
                    Some("steam.exe" | "steamwebhelper.exe")
                )
                && GetForegroundWindow() == win
                && GetLastInputInfo(&mut input) != 0
                && input.dwTime == stamp
                && IsWindow(before) != 0
            {
                ShowWindowAsync(win, SW_SHOWMINNOACTIVE);
                SetForegroundWindow(before);
            }
            break;
        }
        sent
    }
}
pub fn install(app: u32, disk: Option<char>) -> bool {
    if app == 0 {
        return false;
    }
    let root = steam_folder();
    let exe = root.join("steam.exe");
    if !exe.is_absolute() || !exe.is_file() {
        return false;
    }
    let mut args = format!("-silent +app_install {app}");
    if let Some(letter) = disk {
        let Some(index) = crate::library::downloads::volume(&root, letter) else {
            return false;
        };
        args.push_str(&format!(" {index}"));
    }
    if cfg!(test) {
        return false;
    }
    let sent = launch_install(&exe, &args);
    log(&format!(
        "Steam app={app} install request dispatched={sent}"
    ));
    sent
}
fn open_uri(target: &str, show: i32) -> bool {
    if !["https://", "steam://", "com.epicgames.launcher://"]
        .iter()
        .any(|prefix| target.starts_with(prefix))
        || target.contains(['\0', '"', '\r', '\n'])
    {
        return false;
    }
    if let Some(route) = target.strip_prefix("steam://") {
        let exe = steam_folder().join("steam.exe");
        let kind = route.split('/').next().unwrap_or_default();
        if exe.is_absolute() && exe.is_file() {
            let mut command = std::process::Command::new(exe);
            if let Some(id) = route
                .strip_prefix("run/")
                .and_then(|v| v.parse::<u32>().ok())
            {
                command.arg("-silent").arg("-applaunch").arg(id.to_string());
            } else {
                command.arg(target);
            }
            match command.spawn() {
                Ok(_) => {
                    log(&format!("Steam {kind}: dispatched"));
                    return true;
                }
                Err(e) => log(&format!(
                    "Steam {kind}: spawn failed {:?}",
                    e.raw_os_error()
                )),
            }
        }
    }
    let status = unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            wide(target).as_ptr(),
            null(),
            null(),
            show,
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
pub fn active(dir: &Path) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{Diagnostics::ToolHelp::*, Threading::*},
    };
    if !dir.is_absolute() || dir.parent().is_none() {
        return false;
    }
    let prefix = format!(
        "{}\\",
        dir.to_string_lossy().trim_end_matches('\\').to_lowercase()
    );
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
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
            if !handle.is_null() {
                let mut len = 2048;
                let mut name = [0u16; 2048];
                if QueryFullProcessImageNameW(handle, 0, name.as_mut_ptr(), &mut len) != 0 {
                    found = String::from_utf16_lossy(&name[..len as usize])
                        .to_lowercase()
                        .starts_with(&prefix);
                }
                CloseHandle(handle);
                if found {
                    break;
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
    fetch_part(host, path, auth, None)
}
pub fn store_header(path: &str) -> Option<String> {
    let head = fetch_part("store.steampowered.com", path, false, Some(65536))?;
    Some(String::from_utf8_lossy(&head).into_owned())
}
// Reuse a worker’s WinHTTP connection pool without cookies.
fn http_session() -> Handle {
    unsafe {
        let agent = Handle(WinHttpOpen(
            wide("DashLauncher/1.0").as_ptr(),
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
thread_local! {static PUBLIC_HTTP: std::rc::Rc<Handle>=std::rc::Rc::new(http_session());}
static COMMUNITY_PAUSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn fetch_part(host: &str, path: &str, auth: bool, limit: Option<usize>) -> Option<Vec<u8>> {
    fetch_progress(host, path, auth, limit, |_| {})
}
pub fn fetch_progress(
    host: &str,
    path: &str,
    auth: bool,
    limit: Option<usize>,
    mut progress: impl FnMut(usize),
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
        if community
            && COMMUNITY_PAUSED.load(std::sync::atomic::Ordering::Relaxed) > crate::library::now()
        {
            return None;
        }
        let agent = if auth {
            std::rc::Rc::new(http_session())
        } else {
            PUBLIC_HTTP.with(Clone::clone)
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
            if host.ends_with("steampowered.com") || host == "steamcommunity.com" {
                log(&format!("HTTP {host} status={code}"));
            }
            if community && matches!(code, 429 | 503) {
                COMMUNITY_PAUSED.store(
                    crate::library::now() + 180,
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
            return None;
        }
        let mut data = Vec::new();
        let mut buf = [0u8; 16384];
        let max = if asset { 192 } else { 12 };
        while data.len() <= max * 1024 * 1024 {
            let mut n = 0;
            if WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n) == 0 {
                return None;
            }
            if n == 0 {
                return Some(data);
            }
            data.extend_from_slice(&buf[..n as usize]);
            progress(data.len());
            if limit.is_some_and(|cap| data.len() >= cap) {
                return Some(data);
            }
        }
        None
    }
}
