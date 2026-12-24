//! Elect one UI process per Windows session before starting GPUI.
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM},
    System::Threading::CreateMutexW,
    UI::WindowsAndMessaging::*,
};

fn claim(name: &str) -> std::io::Result<Option<OwnedHandle>> {
    let name: Vec<_> = name.encode_utf16().chain([0]).collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        let error = GetLastError();
        if handle.is_null() {
            return Err(std::io::Error::from_raw_os_error(error as i32));
        }
        let guard = OwnedHandle::from_raw_handle(handle);
        Ok((error != ERROR_ALREADY_EXISTS).then_some(guard))
    }
}

const MARK: *const u16 = windows_sys::w!("DASH.Launcher.MainWindow.6ee008ff");

pub fn mark(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = HasWindowHandle::window_handle(window) {
        if let RawWindowHandle::Win32(win) = handle.as_raw() {
            let hwnd = win.hwnd.get() as HWND;
            unsafe {
                SetPropW(hwnd, MARK, hwnd);
            }
        }
    }
}

unsafe extern "system" fn find(hwnd: HWND, data: LPARAM) -> i32 {
    if GetPropW(hwnd, MARK) == hwnd && IsWindowVisible(hwnd) != 0 {
        *(data as *mut HWND) = hwnd;
        return 0;
    }
    1
}

pub fn enter() -> std::io::Result<Option<OwnedHandle>> {
    let guard = claim(r"Local\DASH.Launcher.6ee008ff")?;
    if guard.is_none() {
        // The winner might still be constructing its first window.
        for _ in 0..40 {
            let mut hwnd: HWND = std::ptr::null_mut();
            unsafe {
                EnumWindows(Some(find), &mut hwnd as *mut HWND as LPARAM);
                if !hwnd.is_null() {
                    if IsIconic(hwnd) != 0 {
                        ShowWindowAsync(hwnd, SW_RESTORE);
                    }
                    SetForegroundWindow(hwnd);
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    Ok(guard)
}

#[test]
fn simultaneous_launches_have_one_winner_and_release_on_exit() {
    let name = format!(r"Local\DASH.Test.{}", std::process::id());
    let barrier = std::sync::Barrier::new(20);
    std::thread::scope(|s| {
        let threads: Vec<_> = (0..20)
            .map(|_| {
                s.spawn(|| {
                    barrier.wait();
                    claim(&name).unwrap()
                })
            })
            .collect();
        let winners: Vec<_> = threads
            .into_iter()
            .filter_map(|t| t.join().unwrap())
            .collect();
        assert_eq!(winners.len(), 1);
    });
    assert!(claim(&name).unwrap().is_some());
}
