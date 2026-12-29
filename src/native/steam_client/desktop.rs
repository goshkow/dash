//! A second launch can attach to a hidden client started by an earlier DASH.
//! This is a routing hint only. It never grants ownership of the process.

#[cfg(any(windows, test))]
fn desktop_name() -> Option<&'static str> {
    super::HIDDEN_DESKTOP_PATH
        .strip_prefix("WinSta0\\")
        .filter(|name| !name.is_empty() && !name.contains(['\\', '\0']))
}

#[cfg(any(windows, test))]
fn dash_name(buffer: &[u16]) -> bool {
    // UOI_NAME returns the desktop component without the window station.
    buffer
        .iter()
        .position(|&c| c == 0)
        .zip(desktop_name())
        .is_some_and(|(end, name)| buffer[..end].iter().copied().eq(name.encode_utf16()))
}

#[cfg(windows)]
pub(super) fn on_dash_desktop(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        System::StationsAndDesktops::{
            CloseDesktop, EnumDesktopWindows, OpenDesktopW, DESKTOP_ENUMERATE, DESKTOP_READOBJECTS,
            HDESK,
        },
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    };

    struct Desktop(HDESK);
    impl Drop for Desktop {
        fn drop(&mut self) {
            unsafe {
                CloseDesktop(self.0);
            }
        }
    }

    struct Search {
        pid: u32,
        found: bool,
    }
    unsafe extern "system" fn inspect(window: HWND, data: LPARAM) -> i32 {
        // EnumDesktopWindows calls us synchronously while Search is live.
        let search = unsafe { &mut *(data as *mut Search) };
        let mut owner = 0;
        if unsafe { GetWindowThreadProcessId(window, &mut owner) } != 0 && owner == search.pid {
            search.found = true;
            return 0;
        }
        1
    }

    let Some(name) = desktop_name().filter(|_| pid != 0) else {
        return false;
    };
    // Do not create a desktop or switch the calling thread. A different DASH
    // process may have opened this desktop before the current one started.
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let access = DESKTOP_READOBJECTS | DESKTOP_ENUMERATE;
    let handle = unsafe { OpenDesktopW(wide.as_ptr(), 0, 0, access) };
    if handle.is_null() {
        return false;
    }
    let desktop = Desktop(handle);
    let mut search = Search { pid, found: false };
    unsafe {
        EnumDesktopWindows(
            desktop.0,
            Some(inspect),
            (&mut search as *mut Search) as LPARAM,
        );
    }
    // Steam can be between windows during startup. Keep the desktop open
    // during the thread query, including when DASH has just restarted.
    search.found || thread_on_desktop(pid)
}

#[cfg(windows)]
fn thread_on_desktop(pid: u32) -> bool {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD,
                THREADENTRY32,
            },
            StationsAndDesktops::{GetThreadDesktop, GetUserObjectInformationW, UOI_NAME},
            Threading::{
                GetProcessIdOfThread, OpenThread, WaitForSingleObject,
                THREAD_QUERY_LIMITED_INFORMATION, THREAD_SYNCHRONIZE,
            },
        },
    };

    fn matches_thread(pid: u32, tid: u32) -> bool {
        unsafe {
            // A snapshot can outlive a thread. Pin the current thread object,
            // recheck its owner and reject an exit during the desktop query.
            let thread = OpenThread(
                THREAD_QUERY_LIMITED_INFORMATION | THREAD_SYNCHRONIZE,
                0,
                tid,
            );
            if thread.is_null() {
                return false;
            }
            let _thread = OwnedHandle::from_raw_handle(thread);
            if GetProcessIdOfThread(thread) != pid {
                return false;
            }
            // GetThreadDesktop returns a borrowed HDESK. Never close it.
            let desktop = GetThreadDesktop(tid);
            let mut name = [0u16; 128];
            !desktop.is_null()
                && GetUserObjectInformationW(
                    desktop,
                    UOI_NAME,
                    name.as_mut_ptr().cast(),
                    std::mem::size_of_val(&name) as u32,
                    std::ptr::null_mut(),
                ) != 0
                && dash_name(&name)
                && WaitForSingleObject(thread, 0) == WAIT_TIMEOUT
        }
    }

    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let _snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut row = THREADENTRY32::default();
        row.dwSize = std::mem::size_of_val(&row) as u32;
        let mut valid = Thread32First(snapshot, &mut row);
        while valid != 0 {
            if row.th32OwnerProcessID == pid && matches_thread(pid, row.th32ThreadID) {
                return true;
            }
            row.dwSize = std::mem::size_of_val(&row) as u32;
            valid = Thread32Next(snapshot, &mut row);
        }
    }
    false
}

#[cfg(not(windows))]
pub(super) fn on_dash_desktop(_pid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_requires_an_exact_terminated_name() {
        let wide = |name: &str| name.encode_utf16().collect::<Vec<_>>();
        assert!(dash_name(&wide("DASH_Steam_Hidden\0")));
        for invalid in [
            "Default\0",
            "DASH_Steam_Hidden",
            "DASH_Steam_Hidden2\0",
            "DASH_Steam\0",
            "\0",
        ] {
            assert!(!dash_name(&wide(invalid)));
        }
    }

    #[test]
    fn desktop_rejects_missing_process() {
        assert!(!on_dash_desktop(0));
        assert!(!on_dash_desktop(u32::MAX));
    }

    // The per-user UID must come from the Steam entry on the test PC.
    // Probe all its top-level HWNDs rather than guessing a window class.
    // A negative result means no rectangle returned for these pairs only.
    #[cfg(windows)]
    #[test]
    #[ignore = "read only a running Steam client's notification icon bounds"]
    fn inspect_notification_area() {
        use super::super::{number, running, ACTIVE};
        use windows_sys::Win32::{
            Foundation::{HWND, LPARAM, RECT},
            System::StationsAndDesktops::{
                CloseDesktop, EnumDesktopWindows, OpenDesktopW, DESKTOP_ENUMERATE,
                DESKTOP_READOBJECTS,
            },
            UI::{
                Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER},
                WindowsAndMessaging::GetWindowThreadProcessId,
            },
        };

        struct ClientWindows {
            pid: u32,
            helpers: Vec<u32>,
            uid: u32,
            client_checks: usize,
            helper_checks: usize,
            found: bool,
        }
        unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
            let client = unsafe { &mut *(data as *mut ClientWindows) };
            let mut pid = 0;
            if unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } == 0 {
                return 1;
            }
            if pid == client.pid {
                client.client_checks += 1;
            } else if client.helpers.contains(&pid) {
                client.helper_checks += 1;
            } else {
                return 1;
            }
            // Keep the HDESK open during the query.
            let key = NOTIFYICONIDENTIFIER {
                cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: hwnd,
                uID: client.uid,
                ..Default::default()
            };
            let mut rect = RECT::default();
            let result = unsafe { Shell_NotifyIconGetRect(&key, &mut rect) };
            client.found |= result >= 0 || rect.right > rect.left || rect.bottom > rect.top;
            1
        }

        let uid = std::env::var("DASH_TEST_STEAM_TRAY_UID")
            .expect("Steam notification icon UID")
            .parse::<u32>()
            .unwrap();
        let logs = std::env::var_os("DASH_TEST_STEAM_LOGS").expect("DASH_TEST_STEAM_LOGS");
        let exe = std::path::Path::new(&logs)
            .parent()
            .unwrap()
            .join("steam.exe");
        let pid = number(ACTIVE, "pid");
        assert!(pid != 0 && running(pid, &exe) && on_dash_desktop(pid));
        let mut client = ClientWindows {
            pid,
            helpers: super::super::find_steam_webhelpers(exe.parent().unwrap()),
            uid,
            client_checks: 0,
            helper_checks: 0,
            found: false,
        };
        for name in ["Default", desktop_name().unwrap()] {
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            let access = DESKTOP_READOBJECTS | DESKTOP_ENUMERATE;
            let desktop = unsafe { OpenDesktopW(wide.as_ptr(), 0, 0, access) };
            assert!(!desktop.is_null());
            let ok = unsafe {
                let ptr = &mut client as *mut ClientWindows;
                let result = EnumDesktopWindows(desktop, Some(collect), ptr as LPARAM);
                CloseDesktop(desktop);
                result
            };
            assert!(ok != 0, "could not enumerate desktop");
        }
        eprintln!(
            "Steam notification queries client={} helpers={} icon_reported={}",
            client.client_checks, client.helper_checks, client.found
        );
        assert!(
            number(ACTIVE, "pid") == pid && running(pid, &exe),
            "client replaced"
        );
        assert!(client.client_checks > 0, "could not query the Steam HWNDs");
        assert!(
            !client.found,
            "Shell reported an icon or supplied a rectangle"
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "read only a running DASH Steam session and its interactive game"]
    fn inspect_hidden_helpers() {
        use super::super::{
            find_steam_webhelpers, number, process_image_path, running, webhelper_in_root, ACTIVE,
        };
        use std::{collections::HashSet, path::Path, thread::sleep, time::Duration};
        use windows_sys::Win32::{
            Foundation::{HWND, LPARAM},
            System::StationsAndDesktops::{
                CloseDesktop, EnumDesktopWindows, OpenDesktopW, DESKTOP_ENUMERATE,
                DESKTOP_READOBJECTS,
            },
            UI::WindowsAndMessaging::GetWindowThreadProcessId,
        };

        struct Scan {
            steam: Vec<u32>,
            game: u32,
            game_seen: bool,
            leaked: bool,
        }
        unsafe extern "system" fn inspect(window: HWND, data: LPARAM) -> i32 {
            let scan = unsafe { &mut *(data as *mut Scan) };
            let mut owner = 0;
            if unsafe { GetWindowThreadProcessId(window, &mut owner) } != 0 {
                // Include invisible windows. Never read a window's title or contents.
                scan.game_seen |= owner == scan.game;
                scan.leaked |= scan.steam.contains(&owner);
            }
            1
        }

        let logs = std::env::var_os("DASH_TEST_STEAM_LOGS").expect("DASH_TEST_STEAM_LOGS");
        let root = Path::new(&logs).parent().unwrap();
        let game: u32 = std::env::var("DASH_TEST_GAME_PID")
            .unwrap()
            .parse()
            .unwrap();
        let client = number(ACTIVE, "pid");
        let mut verified = HashSet::new();
        let mut uncertain = HashSet::new();
        for sample in 0..5 {
            if sample != 0 {
                sleep(Duration::from_millis(500));
            }
            assert!(number(ACTIVE, "pid") == client && running(client, &root.join("steam.exe")));
            assert!(on_dash_desktop(client), "Steam desktop");
            assert!(process_image_path(game).is_some() && !on_dash_desktop(game));
            let mut steam = find_steam_webhelpers(root);
            for &helper in &steam {
                let mut hidden = on_dash_desktop(helper);
                if !hidden {
                    sleep(Duration::from_millis(50));
                    hidden = on_dash_desktop(helper);
                }
                // A short-lived CEF worker can exit during the desktop query.
                if process_image_path(helper).is_some_and(|p| webhelper_in_root(&p, root)) {
                    if hidden {
                        verified.insert(helper);
                    } else {
                        uncertain.insert(helper);
                    }
                }
            }
            steam.push(client);
            let mut scan = Scan {
                steam,
                game,
                game_seen: false,
                leaked: false,
            };
            let access = DESKTOP_READOBJECTS | DESKTOP_ENUMERATE;
            let desktop = unsafe { OpenDesktopW(windows_sys::w!("Default"), 0, 0, access) };
            assert!(!desktop.is_null(), "cannot open Default desktop");
            let ok = unsafe {
                let result =
                    EnumDesktopWindows(desktop, Some(inspect), (&mut scan as *mut Scan) as LPARAM);
                CloseDesktop(desktop);
                result
            };
            assert!(ok != 0 && scan.game_seen, "game missing on Default desktop");
            assert!(!scan.leaked, "Steam window on Default desktop");
            assert!(number(ACTIVE, "pid") == client, "Steam client changed");
        }
        assert!(!verified.is_empty(), "no accessible Steam helpers verified");
        eprintln!(
            "desktop samples=5 hidden_helpers={} unverified_helpers={} steam_windows_on_default=0",
            verified.len(),
            uncertain.len()
        );
    }
}
