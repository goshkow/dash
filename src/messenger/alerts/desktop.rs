//! A single, non-activating desktop preview. The launcher owns message validity,
//! this module owns the HWND and the desktop on which it is allowed to appear.
use crate::{messenger::Messenger, Launcher};
use gpui::{
    bounds, div, point, size, App, AppContext, Context, DevicePixels, DisplayId, Global,
    IntoElement, Render, Subscription, WeakEntity, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::Duration;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        CreateRoundRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow,
        SetWindowRgn, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
    },
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Shell::{
            DefSubclassProc, RemoveWindowSubclass, SHQueryUserNotificationState, SetWindowSubclass,
            QUNS_ACCEPTS_NOTIFICATIONS,
        },
        WindowsAndMessaging::{
            GetClassNameW, GetClientRect, GetForegroundWindow, GetShellWindow, GetWindowLongPtrW,
            GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, SetForegroundWindow,
            SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindowAsync,
            GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
            SW_HIDE, SW_RESTORE, USER_DEFAULT_SCREEN_DPI, WDA_EXCLUDEFROMCAPTURE, WM_MOUSEACTIVATE,
            WM_NCDESTROY, WS_CHILD, WS_DISABLED, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Placement {
    host: isize,
    monitor: u64,
    dpi: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    diameter: i32,
}

impl Placement {
    fn normal_dash_window(style: u32, extended: u32) -> bool {
        style & (WS_CHILD | WS_DISABLED | WS_POPUP) == 0
            && extended & (WS_EX_APPWINDOW | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) == WS_EX_APPWINDOW
    }

    fn capture(cx: &App) -> Option<Self> {
        let mut state = 0;
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut client = RECT::default();
        let (mut dpi, mut vertical, mut pid) = (0, 0, 0);
        unsafe {
            let host = GetForegroundWindow();
            if host.is_null()
                || IsWindowVisible(host) == 0
                || IsIconic(host) != 0
                || GetWindowThreadProcessId(host, &mut pid) == 0
                || SHQueryUserNotificationState(&mut state) != 0
                || state != QUNS_ACCEPTS_NOTIFICATIONS
            {
                return None;
            }
            let dash = pid == std::process::id();
            if dash {
                let active = cx.active_window()?;
                if (active.downcast::<Launcher>().is_none()
                    && active.downcast::<Messenger>().is_none())
                    || !Self::normal_dash_window(
                        GetWindowLongPtrW(host, GWL_STYLE) as u32,
                        GetWindowLongPtrW(host, GWL_EXSTYLE) as u32,
                    )
                {
                    return None;
                }
            }
            // Check for a full-screen application on its own monitor, even
            // when the taskbar clock is on a different display.
            let foreground = MonitorFromWindow(host, MONITOR_DEFAULTTONEAREST);
            if GetMonitorInfoW(foreground, &mut info) == 0 || GetClientRect(host, &mut client) == 0
            {
                return None;
            }
            // Some borderless games and presentation windows do not set a shell state.
            let screen = info.rcMonitor;
            if client.right >= screen.right - screen.left
                && client.bottom >= screen.bottom - screen.top
                && host != GetShellWindow()
                && !(dash && IsZoomed(host) != 0)
            {
                // Explorer can focus the desktop's WorkerW rather than Progman
                // when the user minimizes the last application.
                let mut class = [0u16; 32];
                let len = GetClassNameW(host, class.as_mut_ptr(), class.len() as i32);
                if !class[..len as usize]
                    .iter()
                    .copied()
                    .eq("WorkerW".encode_utf16())
                {
                    return None;
                }
            }
            // Win32 defines the primary screen's origin as (0,0). Use its
            // work area and effective DPI, never the size or DPI of DASH.
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            if (monitor != foreground && GetMonitorInfoW(monitor, &mut info) == 0)
                || GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut vertical) < 0
                || dpi != vertical
            {
                return None;
            }
            Self::place(host as isize, monitor as u64, dpi, info.rcWork)
        }
    }

    fn place(host: isize, monitor: u64, dpi: u32, work: RECT) -> Option<Self> {
        let device = |px: f32| (px * dpi as f32 / USER_DEFAULT_SCREEN_DPI as f32).round() as i32;
        let (width, height, margin) = (device(356.), device(88.), device(16.));
        if dpi == 0 || work.right - work.left < width || work.bottom - work.top < height {
            return None;
        }
        Some(Self {
            host,
            monitor,
            dpi,
            width,
            height,
            x: (work.right - width - margin).max(work.left),
            y: (work.bottom - height - margin).max(work.top),
            diameter: device(32.),
        })
    }

    fn options(self) -> WindowOptions {
        let area = bounds(
            point(DevicePixels(self.x), DevicePixels(self.y)),
            size(DevicePixels(self.width), DevicePixels(self.height)),
        )
        .to_pixels(self.dpi as f32 / USER_DEFAULT_SCREEN_DPI as f32);
        WindowOptions {
            kind: WindowKind::PopUp,
            display_id: Some(DisplayId::new(self.monitor)),
            window_bounds: Some(WindowBounds::Windowed(area)),
            window_background: WindowBackgroundAppearance::Transparent,
            titlebar: None,
            focus: false,
            show: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        }
    }

    fn present(self, hwnd: HWND) -> bool {
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let mask = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (style | mask) as _);
            if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & mask != mask
                || SetWindowSubclass(hwnd, Some(passive), 1, 0) == 0
            {
                return false;
            }
            // Exclude the chat preview from screen capture on supported Windows builds.
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            let region = CreateRoundRectRgn(
                0,
                0,
                self.width + 1,
                self.height + 1,
                self.diameter,
                self.diameter,
            );
            if region.is_null() {
                return false;
            }
            if SetWindowRgn(hwnd, region, 0) == 0 {
                DeleteObject(region); // On success Windows owns the region.
                return false;
            }
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                self.x,
                self.y,
                self.width,
                self.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            ) != 0
        }
    }
}

// GPUI explicitly returns MA_ACTIVATE, overriding WS_EX_NOACTIVATE on mouse down.
// Deliver the click without making this popup the foreground application.
unsafe extern "system" fn passive(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE as LRESULT;
    }
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(passive), id);
        }
        DefSubclassProc(hwnd, message, wp, lp)
    }
}

fn handle(window: &Window) -> Option<HWND> {
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    Some(raw.hwnd.get() as HWND)
}

// Invalidate the previous ticket synchronously, including while its open_window
// task is pending. Never retarget an existing button between mouse down and up.
struct Current {
    ticket: u64,
    placement: Placement,
    hwnd: isize,
}
impl Global for Current {}

impl Current {
    fn target(&self, ticket: u64, placement: Option<Placement>) -> Option<Placement> {
        placement.filter(|p| self.ticket == ticket && p.host == self.placement.host)
    }

    fn matches(&self, ticket: u64, placement: Option<Placement>) -> bool {
        self.target(ticket, placement) == Some(self.placement)
    }
}

pub(super) fn matches_foreground(ticket: u64, cx: &App) -> bool {
    cx.try_global::<Current>()
        .is_some_and(|active| active.matches(ticket, Placement::capture(cx)))
}

pub(super) fn can_click(ticket: u64, cx: &App) -> bool {
    matches_foreground(ticket, cx)
        && cx.try_global::<Current>().is_some_and(|active| {
            active.hwnd != 0 && unsafe { IsWindowVisible(active.hwnd as HWND) != 0 }
        })
}

struct Popup {
    owner: WeakEntity<Launcher>,
    ticket: u64,
    _closed: Subscription,
}

impl Render for Popup {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if cx
            .try_global::<Current>()
            .is_some_and(|active| active.ticket == self.ticket)
        {
            if let Some(card) = self.owner.upgrade().and_then(|owner| {
                owner
                    .read(cx)
                    .desktop_chat_card(self.owner.clone(), self.ticket, cx)
            }) {
                return card;
            }
        }
        dismiss(w, cx, self.ticket);
        div()
    }
}

fn invalidate(ticket: u64, cx: &mut App) {
    if cx
        .try_global::<Current>()
        .is_some_and(|active| active.ticket == ticket)
    {
        cx.remove_global::<Current>();
    }
}

fn closed(owner: WeakEntity<Launcher>, ticket: u64, cx: &mut App) {
    invalidate(ticket, cx);
    // The launcher may still be updating (replacement or explicit dismissal).
    cx.defer(move |cx| {
        let _ = owner.update(cx, |app, cx| app.desktop_chat_closed(ticket, cx));
    });
}

fn dismiss(window: &mut Window, cx: &mut App, ticket: u64) {
    invalidate(ticket, cx);
    if let Some(hwnd) = handle(window) {
        unsafe {
            ShowWindowAsync(hwnd, SW_HIDE);
        }
    }
    window.remove_window();
}

pub(super) fn show(owner: WeakEntity<Launcher>, ticket: u64, cx: &mut App) -> bool {
    if cfg!(any(test, feature = "previews")) {
        return false;
    }
    let Some(placement) = Placement::capture(cx) else {
        return false;
    };
    for old in cx
        .windows()
        .into_iter()
        .filter_map(|h| h.downcast::<Popup>())
    {
        let _ = old.update(cx, |popup, w, cx| dismiss(w, cx, popup.ticket));
    }
    cx.set_global(Current {
        ticket,
        placement,
        hwnd: 0,
    });
    let view_owner = owner.clone();
    let opening = cx.open_window(placement.options(), move |window, cx| {
        let id = Window::window_handle(window).window_id();
        let notify = view_owner.clone();
        let subscription = cx.on_window_closed(move |cx, removed| {
            if removed == id {
                closed(notify.clone(), ticket, cx);
            }
        });
        cx.new(|_| Popup {
            owner: view_owner,
            ticket,
            _closed: subscription,
        })
    });
    cx.spawn(async move |cx| {
        let Ok(popup) = opening.await else {
            cx.update(|cx| closed(owner, ticket, cx));
            return;
        };
        // SetWindowPos synchronously sends WM_SIZE and WM_MOVE. Their callbacks
        // borrow GPUI's App, so release the update borrow before presenting.
        let mut displayed = None;
        loop {
            let target = popup.update(cx, |view, w, cx| {
                let hwnd = handle(w)?;
                let next = cx
                    .try_global::<Current>()?
                    .target(ticket, Placement::capture(cx))?;
                if (displayed.is_some() && unsafe { IsWindowVisible(hwnd) == 0 })
                    || !view
                        .owner
                        .upgrade()?
                        .read(cx)
                        .desktop_chat_active(ticket, cx)
                {
                    return None;
                }
                if displayed != Some(next) {
                    let active = cx.global_mut::<Current>();
                    active.hwnd = hwnd as isize;
                    active.placement = next;
                }
                Some((hwnd, next))
            });
            let Ok(Some((hwnd, next))) = target else {
                break;
            };
            if displayed != Some(next) {
                if !next.present(hwnd) {
                    break;
                }
                displayed = Some(next);
            }
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
        }
        let _ = popup.update(cx, |_, w, cx| dismiss(w, cx, ticket));
    })
    .detach();
    true
}

// Only an explicit click may restore the chat. A new chat window already
// opens focused. Do not steal focus if the desktop changes in the meantime.
pub(super) fn activate_chat(app: &Launcher, cx: &mut App) {
    let Some(chat) = app.rt.messenger.window else {
        return;
    };
    let source = unsafe { GetForegroundWindow() } as isize;
    cx.spawn(async move |cx| {
        let Ok(Some(hwnd)) = chat.update(cx, |_, w, _| handle(w)) else {
            return;
        };
        unsafe {
            if source != 0 && GetForegroundWindow() as isize == source {
                if IsIconic(hwnd) != 0 {
                    ShowWindowAsync(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
            }
        }
    })
    .detach();
}

// Caller owns a hidden static window on the isolated Win32 test desktop.
#[cfg(test)]
pub(crate) fn check_desktop_popup(hwnd: HWND) {
    use windows_sys::Win32::{
        Graphics::Gdi::{CreateRectRgn, GetWindowRgn, PtInRegion},
        UI::WindowsAndMessaging::{GetWindowRect, SendMessageW, WS_EX_TOPMOST},
    };
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        assert_ne!(GetMonitorInfoW(monitor, &mut info), 0);
        let (mut dpi, mut vertical) = (0, 0);
        assert_eq!(
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut vertical),
            0
        );
        let p = Placement::place(0, monitor as u64, dpi, info.rcWork).unwrap();
        assert!(p.present(hwnd));
        assert_ne!(IsWindowVisible(hwnd), 0);
        let flags = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
        assert_eq!(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & flags, flags);
        assert_eq!(
            SendMessageW(hwnd, WM_MOUSEACTIVATE, 0, 0),
            MA_NOACTIVATE as isize
        );
        let mut actual = RECT::default();
        assert_ne!(GetWindowRect(hwnd, &mut actual), 0);
        let margin = (16. * dpi as f32 / USER_DEFAULT_SCREEN_DPI as f32).round() as i32;
        assert_eq!((actual.left, actual.top), (p.x, p.y));
        assert_eq!(actual.right, info.rcWork.right - margin);
        assert_eq!(actual.bottom, info.rcWork.bottom - margin);
        let region = CreateRectRgn(0, 0, 1, 1);
        assert!(!region.is_null());
        let valid = GetWindowRgn(hwnd, region) != 0
            && PtInRegion(region, 0, 0) == 0
            && PtInRegion(region, p.width / 2, p.height / 2) != 0;
        DeleteObject(region);
        assert!(valid);
        println!("native chat popup {}x{} at {},{} margin {} dpi {}, round clip and mouse activation verified", p.width, p.height, p.x, p.y, margin, dpi);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{WS_MAXIMIZE, WS_OVERLAPPEDWINDOW};

    #[test]
    fn normal_and_maximized_dash_windows_allow_previews_but_popups_do_not() {
        assert!(Placement::normal_dash_window(
            WS_OVERLAPPEDWINDOW,
            WS_EX_APPWINDOW
        ));
        assert!(Placement::normal_dash_window(
            WS_OVERLAPPEDWINDOW | WS_MAXIMIZE,
            WS_EX_APPWINDOW
        ));
        assert!(!Placement::normal_dash_window(WS_POPUP, WS_EX_APPWINDOW));
        assert!(!Placement::normal_dash_window(WS_DISABLED, WS_EX_APPWINDOW));
        assert!(!Placement::normal_dash_window(
            0,
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW
        ));
        assert!(!Placement::normal_dash_window(
            0,
            WS_EX_APPWINDOW | WS_EX_TOOLWINDOW
        ));
    }

    #[test]
    fn clock_follows_primary_work_area_but_clicks_wait_for_the_new_geometry() {
        let screen = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let first = Placement::place(10, 11, 96, screen).unwrap();
        let current = Current {
            ticket: 4,
            placement: first,
            hwnd: 20,
        };
        assert_eq!((first.x, first.y), (1548, 936));
        let changed = Placement::place(
            10,
            13,
            144,
            RECT {
                right: 2560,
                bottom: 1376,
                ..screen
            },
        )
        .unwrap();
        assert_eq!((changed.x, changed.y), (2002, 1220));
        assert_eq!(current.target(4, Some(changed)), Some(changed));
        assert!(!current.matches(4, Some(changed)));
        assert_eq!(
            current.target(
                4,
                Some(Placement {
                    host: 11,
                    ..changed
                })
            ),
            None
        );
        assert_eq!(current.target(3, Some(changed)), None);
    }

    #[test]
    fn mouse_down_does_not_activate_the_popup_or_swallow_the_click() {
        let result = unsafe { passive(std::ptr::null_mut(), WM_MOUSEACTIVATE, 0, 0, 1, 0) };
        assert_eq!(result, MA_NOACTIVATE as LRESULT);
    }

    #[test]
    fn work_area_respects_negative_origins_fractional_scaling_and_taskbar() {
        let area = RECT {
            left: -1920,
            top: -50,
            right: -40,
            bottom: 950,
        };
        let p = Placement::place(1, 2, 120, area).unwrap();
        assert_eq!((p.width, p.height, p.diameter), (445, 110, 40));
        assert_eq!((p.x + p.width, p.y + p.height), (-60, 930));
        assert!(Placement::place(1, 2, 0, area).is_none());
        assert!(Placement::place(1, 2, 120, RECT { left: -470, ..area }).is_none());
    }

    #[test]
    fn stale_clicks_are_dropped_on_replacement_or_foreground_change() {
        let area = RECT {
            left: 0,
            top: 0,
            right: 356,
            bottom: 88,
        };
        let placement = Placement::place(10, 11, 96, area).unwrap();
        assert_eq!((placement.x, placement.y), (0, 0));
        let current = Current {
            ticket: 4,
            placement,
            hwnd: 20,
        };
        assert!(current.matches(4, Some(placement)));
        assert!(!current.matches(3, Some(placement)));
        assert!(!current.matches(4, None));
        assert!(!current.matches(
            4,
            Some(Placement {
                host: 12,
                ..placement
            })
        ));
    }
}
