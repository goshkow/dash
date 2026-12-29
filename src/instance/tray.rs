//! One notification icon on the main HWND's UI thread. Only the marker is
//! shared with a second DASH process looking for the hidden main window.
use std::{cell::Cell, mem::size_of, ptr, sync::OnceLock};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Shell::{
            Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
            NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION, NINF_KEY, NIN_SELECT, NOTIFYICONDATAW,
            NOTIFYICON_VERSION_4,
        },
        WindowsAndMessaging::*,
    },
};

const MARK: *const u16 = windows_sys::w!("DASH.Launcher.Tray.6ee008ff");
const CALLBACK: u32 = WM_APP + 0x37a;
const ICON_ID: u32 = 1;
const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;

pub(super) enum Action {
    Open,
    Exit,
    Handled,
}

fn taskbar_created() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(windows_sys::w!("TaskbarCreated")) })
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    }
}

struct Icon(HWND);

thread_local! {
    static ICON: Cell<Option<Icon>> = const { Cell::new(None) };
}

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            RemovePropW(self.0, MARK);
            Shell_NotifyIconW(NIM_DELETE, &icon_data(self.0));
        }
    }
}

unsafe fn install(hwnd: HWND) -> bool {
    let mut data = icon_data(hwnd);
    // build.rs embeds DASH.ico as resource 1. Both image handles are shared.
    data.hIcon = LoadImageW(
        GetModuleHandleW(ptr::null()),
        1usize as *const u16,
        IMAGE_ICON,
        GetSystemMetrics(SM_CXSMICON),
        GetSystemMetrics(SM_CYSMICON),
        LR_SHARED,
    );
    if data.hIcon.is_null() {
        data.hIcon = LoadIconW(ptr::null_mut(), IDI_APPLICATION);
    }
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = CALLBACK;
    let mut tip = [0; 128];
    for (dst, unit) in tip.iter_mut().zip("DASH".encode_utf16()) {
        *dst = unit;
    }
    data.szTip = tip;
    // TaskbarCreated may also be sent when an existing icon survives a DPI change.
    if data.hIcon.is_null()
        || (Shell_NotifyIconW(NIM_ADD, &data) == 0 && Shell_NotifyIconW(NIM_MODIFY, &data) == 0)
    {
        return false;
    }
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    Shell_NotifyIconW(NIM_SETVERSION, &data) != 0
}

pub(super) unsafe fn active(hwnd: HWND) -> bool {
    !hwnd.is_null() && GetPropW(hwnd, MARK) == hwnd
}

pub(super) unsafe fn add(hwnd: HWND) -> bool {
    if active(hwnd) {
        return true;
    }
    if hwnd.is_null() || taskbar_created() == 0 {
        return false;
    }
    let icon = Icon(hwnd);
    if !install(hwnd) || SetPropW(hwnd, MARK, hwnd) == 0 {
        return false;
    }
    ICON.with(|slot| slot.set(Some(icon)));
    true
}

pub(super) unsafe fn remove(hwnd: HWND) {
    ICON.with(|slot| {
        if let Some(icon) = slot.take() {
            if icon.0 != hwnd {
                slot.set(Some(icon));
            }
        }
    });
}

struct Menu(HMENU);

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.0) };
    }
}

unsafe fn menu(hwnd: HWND, wp: WPARAM) -> Action {
    const OPEN: usize = 1;
    const EXIT: usize = 2;
    let mut at = POINT {
        x: wp as i16 as i32,
        y: (wp >> 16) as i16 as i32,
    };
    if at.x == -1 && at.y == -1 {
        GetCursorPos(&mut at);
    }
    let handle = CreatePopupMenu();
    if handle.is_null() {
        return Action::Open;
    }
    let menu = Menu(handle);
    if AppendMenuW(menu.0, MF_STRING, OPEN, windows_sys::w!("Открыть DASH")) == 0
        || AppendMenuW(menu.0, MF_SEPARATOR, 0, ptr::null()) == 0
        || AppendMenuW(menu.0, MF_STRING, EXIT, windows_sys::w!("Выйти из DASH")) == 0
    {
        return Action::Open;
    }
    SetMenuDefaultItem(menu.0, OPEN as u32, 0);
    SetForegroundWindow(hwnd);
    let command = TrackPopupMenu(
        menu.0,
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
        at.x,
        at.y,
        0,
        hwnd,
        ptr::null(),
    );
    // The nested menu loop can also process a restore or window destruction.
    if !active(hwnd) {
        return Action::Handled;
    }
    PostMessageW(hwnd, WM_NULL, 0, 0);
    match command as usize {
        OPEN => Action::Open,
        EXIT => Action::Exit,
        _ => {
            Shell_NotifyIconW(NIM_SETFOCUS, &icon_data(hwnd));
            Action::Handled
        }
    }
}

fn callback(lp: LPARAM, context_menu: impl FnOnce() -> Action) -> Action {
    // Version 4 places the icon id in HIWORD(lParam) and the event in LOWORD.
    if (lp as u32 >> 16) != ICON_ID {
        return Action::Handled;
    }
    match lp as u32 & 0xffff {
        NIN_SELECT | KEY_SELECT | WM_LBUTTONUP => Action::Open,
        WM_CONTEXTMENU => context_menu(),
        _ => Action::Handled,
    }
}

pub(super) unsafe fn event(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> Option<Action> {
    if message == CALLBACK {
        return Some(if active(hwnd) {
            callback(lp, || menu(hwnd, wp))
        } else {
            Action::Handled
        });
    }
    if message >= 0xc000 && message == taskbar_created() && active(hwnd) {
        return Some(if install(hwnd) {
            Action::Handled
        } else {
            Action::Open
        });
    }
    None
}

#[test]
fn tray_accepts_only_our_icon_and_requires_the_menu_for_exit() {
    let dispatch = |id, event| callback(((id << 16) | event) as LPARAM, || Action::Exit);
    for select in [NIN_SELECT, KEY_SELECT, WM_LBUTTONUP] {
        assert!(matches!(dispatch(ICON_ID, select), Action::Open));
    }
    assert!(matches!(dispatch(ICON_ID, WM_CONTEXTMENU), Action::Exit));
    assert!(matches!(
        dispatch(ICON_ID + 1, WM_CONTEXTMENU),
        Action::Handled
    ));
    assert!(matches!(dispatch(ICON_ID, WM_MOUSEMOVE), Action::Handled));
}
