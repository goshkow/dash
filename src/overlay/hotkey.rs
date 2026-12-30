//! The shortcut belongs to this thread's message queue. Never intercept keystrokes or
//! load code into a game. Windows can deny access to an executable or the foreground.
pub(super) mod frame;
mod launch;

use super::{Game, Launch, Session, Target};
use gpui::{
    bounds, point, size, Bounds, DevicePixels, DisplayId, Keystroke, Modifiers, Pixels, Window,
    WindowBounds, WindowKind, WindowOptions,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, POINT, RECT, WAIT_FAILED},
    Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MonitorFromRect, HMONITOR, MONITORINFO,
        MONITOR_DEFAULTTONEAREST,
    },
    System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    },
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{
            EnableWindow, GetAsyncKeyState, IsWindowEnabled, RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL,
            MOD_NOREPEAT, MOD_SHIFT, VK_CONTROL, VK_F12, VK_F2, VK_LWIN, VK_MENU, VK_RWIN,
            VK_SHIFT, VK_TAB,
        },
        WindowsAndMessaging::{
            GetClientRect, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
            IsIconic, IsWindowVisible, MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW,
            RemovePropW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindowAsync,
            GWL_EXSTYLE, GWL_STYLE, MSG, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER,
            MWMO_INPUTAVAILABLE, PM_REMOVE, QS_HOTKEY, SW_SHOWNOACTIVATE, USER_DEFAULT_SCREEN_DPI,
            WM_CLOSE, WM_HOTKEY, WM_QUIT, WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
            WS_THICKFRAME,
        },
    },
};

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", from = "serde_json::Value")]
pub enum Shortcut {
    ShiftF2,
    #[default]
    ShiftTab,
    CtrlF2,
    AltF2,
}

// An invalid shortcut in a local profile must not discard the other preferences.
impl From<serde_json::Value> for Shortcut {
    fn from(value: serde_json::Value) -> Self {
        match value.as_str() {
            Some("shift_f2") => Self::ShiftF2,
            Some("shift_tab") => Self::ShiftTab,
            Some("ctrl_f2") => Self::CtrlF2,
            Some("alt_f2") => Self::AltF2,
            _ => Self::default(),
        }
    }
}

impl Shortcut {
    pub fn label(self) -> &'static str {
        match self {
            Self::ShiftF2 => "Shift + F2",
            Self::ShiftTab => "Shift + Tab",
            Self::CtrlF2 => "Ctrl + F2",
            Self::AltF2 => "Alt + F2",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::ShiftF2 => Self::ShiftTab,
            Self::ShiftTab => Self::CtrlF2,
            Self::CtrlF2 => Self::AltF2,
            Self::AltF2 => Self::ShiftF2,
        }
    }

    pub fn previous(self) -> Self {
        match self {
            Self::ShiftF2 => Self::AltF2,
            Self::ShiftTab => Self::ShiftF2,
            Self::CtrlF2 => Self::ShiftTab,
            Self::AltF2 => Self::CtrlF2,
        }
    }

    fn keys(self) -> (u32, u16) {
        match self {
            Self::ShiftF2 => (MOD_SHIFT, VK_F2),
            Self::ShiftTab => (MOD_SHIFT, VK_TAB),
            Self::CtrlF2 => (MOD_CONTROL, VK_F2),
            Self::AltF2 => (MOD_ALT, VK_F2),
        }
    }

    pub(crate) fn matches(self, key: &Keystroke) -> bool {
        let (modifier, vk) = self.keys();
        let expected = Modifiers {
            shift: modifier == MOD_SHIFT,
            control: modifier == MOD_CONTROL,
            alt: modifier == MOD_ALT,
            ..Default::default()
        };
        key.modifiers == expected && key.key == if vk == VK_TAB { "tab" } else { "f2" }
    }
}

#[derive(Default, Clone)]
pub(super) struct Watch {
    pub generation: u64,
    pub games: Vec<Candidate>,
    pub shortcut: Shortcut,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    pub(super) session: Session,
    path: PathBuf,
    exact: bool,
    fallback_dir: Option<PathBuf>,
}

pub(crate) use crate::native::activity_index::is_dedicated_game_dir;
use crate::native::activity_index::normalized;

impl Candidate {
    pub(super) fn bind_executable(&mut self, exe: &Path) -> Option<()> {
        let path = normalized(exe)?;
        if !self.exact && (path == self.path || !path.starts_with(&self.path)) {
            return None;
        }
        self.path = path;
        self.exact = true;
        self.fallback_dir = None;
        Some(())
    }

    fn covers(&self, executable: &Path) -> bool {
        if self.exact {
            executable == self.path
                || self
                    .fallback_dir
                    .as_ref()
                    .is_some_and(|dir| executable.starts_with(dir))
        } else {
            executable.starts_with(&self.path)
        }
    }

    pub(super) fn new(profile: u64, game: &Game, source: &Launch) -> Option<Self> {
        // Shared folders like Downloads or Desktop must never bind the whole
        // directory, while a dedicated game folder allows launcher -> child exe.
        let (path, exact, fallback_dir) = match &source.target {
            Target::File(path) => {
                let fb = normalized(&source.dir).filter(|d| is_dedicated_game_dir(d));
                (path, true, fb)
            }
            _ => (&source.dir, false, None),
        };
        Some(Self {
            session: Session {
                profile,
                uid: game.uid.clone(),
                store: source.target.store(),
            },
            path: normalized(path)?,
            exact,
            fallback_dir,
        })
    }
}

fn select<'a>(candidates: &'a [Candidate], executable: &Path) -> Option<&'a Session> {
    let executable = normalized(executable)?;
    let mut best = None;
    let mut binding = None;
    for item in candidates {
        if !item.covers(&executable) {
            continue;
        }
        // Direct exe matches win over folder matches. Two sessions sharing the
        // winning folder can't safely identify the owner of the overlay.
        let is_exact_hit = item.exact && executable == item.path;
        let depth = if item.exact && !is_exact_hit {
            item.fallback_dir
                .as_ref()
                .map_or(0, |d| d.components().count())
        } else {
            item.path.components().count()
        };
        let rank = (is_exact_hit, depth);
        if Some(rank) > best {
            best = Some(rank);
            binding = Some(&item.session);
        } else if Some(rank) == best && binding != Some(&item.session) {
            binding = None;
        }
    }
    binding
}

// Called only while a game is running. An inaccessible foreground executable
// or missing install data cannot safely rule out the game, so hide previews.
// Unlike select(), ambiguous matches are enough to suppress a notification.
fn suppress_desktop(mut games: impl Iterator<Item = Candidate>, path: Option<&Path>) -> bool {
    let Some(path) = path.and_then(normalized) else {
        return true;
    };
    let Some(first) = games.next() else {
        return true;
    };
    first.covers(&path) || games.any(|candidate| candidate.covers(&path))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Surface {
    hwnd: isize,
    pid: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Popup {
    Panel,
    Timer,
    Message,
}

pub(super) const MESSAGE_MARGIN: f32 = 16.;
pub(super) const MESSAGE_WIDTH: f32 = 308.;
pub(super) const MESSAGE_HEIGHT: f32 = 78.;

impl Surface {
    #[cfg(any(test, feature = "previews"))]
    pub(super) const PREVIEW: Self = Self { hwnd: 0, pid: 0 };

    fn identify(hwnd: HWND) -> Option<Self> {
        let mut pid = 0;
        if hwnd.is_null() || unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } == 0 {
            return None;
        }
        Some(Self {
            hwnd: hwnd as isize,
            pid,
        })
    }

    pub(super) fn of(window: &Window) -> Option<Self> {
        let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        Self::identify(raw.hwnd.get() as HWND)
    }

    pub(super) fn foreground() -> Option<Self> {
        Self::identify(unsafe { GetForegroundWindow() })
    }

    fn game_surface(self) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetClassNameW, GetWindow, GW_OWNER, WS_EX_TOOLWINDOW,
        };
        let hwnd = self.hwnd as HWND;
        let mut class = [0u16; 128];
        unsafe {
            let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
            n > 0
                && !class[..n as usize]
                    .iter()
                    .copied()
                    .eq("#32770".encode_utf16())
                && GetWindow(hwnd, GW_OWNER).is_null()
                && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
        }
    }

    pub(super) fn current_game(games: &[Candidate]) -> Option<(Self, &Session)> {
        if games.is_empty() {
            return None;
        }
        let front = Self::foreground()?;
        if front.pid == std::process::id() || !front.visible() || !front.game_surface() {
            return None;
        }
        Some((front, select(games, &front.executable()?)?))
    }

    pub(super) fn dash_foreground() -> Option<Self> {
        Self::foreground().filter(|w| w.pid == std::process::id())
    }

    // Suppress desktop chat previews even when the overlay is disabled or
    // two games share a folder. An ambiguous match must never bind a shortcut.
    pub(super) fn foreground_game(games: impl Iterator<Item = Candidate>) -> bool {
        let Some(window) = Self::foreground() else {
            return true;
        };
        if window.pid == std::process::id() {
            return false;
        }
        suppress_desktop(games, window.executable().as_deref())
    }

    pub(super) fn focused(self) -> bool {
        Self::foreground() == Some(self)
    }

    pub(super) fn visible_foreground(self) -> bool {
        self.focused() && self.visible()
    }

    pub(super) fn visible(self) -> bool {
        self.valid() && unsafe { IsIconic(self.hwnd as HWND) == 0 }
    }

    pub(super) fn same_process(self, other: Self) -> bool {
        self.pid == other.pid
    }

    // GPUI shows focus:false popups with SW_SHOWNOACTIVATE. Also prevent subsequent
    // mouse activation. Only ever change the newly created DASH notification window.
    pub(super) fn make_passive(window: &Window) -> bool {
        Self::of(window).is_some_and(Self::disable_activation)
    }

    fn disable_activation(self) -> bool {
        let hwnd = self.hwnd as HWND;
        if self.pid != std::process::id() || Self::identify(hwnd) != Some(self) {
            return false;
        }
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let mask = WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (style | mask) as _);
            EnableWindow(hwnd, 0);
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & mask == mask
        }
    }

    pub(super) fn valid(self) -> bool {
        let hwnd = self.hwnd as HWND;
        Self::identify(hwnd) == Some(self) && unsafe { IsWindowVisible(hwnd) != 0 }
    }

    fn executable(self) -> Option<PathBuf> {
        if self.pid == std::process::id() || !self.valid() {
            return None;
        }
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, self.pid);
            if handle.is_null() {
                return None;
            }
            let mut path = vec![0u16; 32768];
            let mut len = path.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len);
            CloseHandle(handle);
            (ok != 0).then(|| OsString::from_wide(&path[..len as usize]).into())
        }
    }

    pub(super) fn matches_game(self, expected: &Session, games: &[Candidate]) -> bool {
        self.visible() && self.verified_window(expected, games)
    }

    // A minimized but still existing window may be resumed from Big Picture.
    // Capturing a frame always uses the stricter matches_game above.
    pub(super) fn verified_window(self, expected: &Session, games: &[Candidate]) -> bool {
        self.valid()
            && self.game_surface()
            && self
                .executable()
                .as_deref()
                .and_then(|path| select(games, path))
                == Some(expected)
    }

    pub(super) fn restore_dash_after_game(self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetDesktopWindow, GetShellWindow, ShowWindow,
        };
        let desktop = || unsafe {
            let front = GetForegroundWindow();
            front.is_null() || front == GetDesktopWindow() || front == GetShellWindow()
        };
        if self.pid != std::process::id() || !self.valid() || !desktop() {
            return;
        }
        let hwnd = self.hwnd as HWND;
        if unsafe { IsIconic(hwnd) } != 0 {
            unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        }
        if self.visible() && desktop() {
            unsafe { SetForegroundWindow(hwnd) };
        }
    }

    pub(super) fn activate_from(self, source: Self) -> bool {
        let dash = self.pid == std::process::id();
        // Only a manual return may reveal the main window parked in the tray.
        // The tray owns its HWND. transfer_from rechecks both windows after
        // a synchronous restore. SW_RESTORE can itself activate DASH.
        #[cfg(not(feature = "previews"))]
        if dash && !self.valid() {
            let hwnd = self.hwnd as HWND;
            if Self::identify(hwnd) != Some(self)
                || !source.visible_foreground()
                || !crate::instance::restore_from_tray(hwnd)
            {
                return false;
            }
            if self.visible_foreground() {
                return true;
            }
        }
        self.transfer_from(source, dash)
    }

    // Restore a minimized game without giving a delayed window message
    // permission to take focus after the user has switched applications.
    pub(super) fn show_game_inactive(self, source: Self) -> bool {
        self.pid != std::process::id()
            && self.valid()
            && self.game_surface()
            && source.pid == std::process::id()
            && source.visible_foreground()
            && unsafe { ShowWindowAsync(self.hwnd as HWND, SW_SHOWNOACTIVATE) != 0 }
    }

    fn transfer_from(self, source: Self, restore: bool) -> bool {
        if !self.valid() || !source.visible_foreground() {
            return false;
        }
        unsafe {
            let hwnd = self.hwnd as HWND;
            if IsIconic(hwnd) != 0 {
                if !restore {
                    return false;
                }
                // DASH's UI windows share this thread. Complete restoration
                // synchronously and check that the source still owns focus.
                windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                if !self.visible() || !source.visible_foreground() {
                    return false;
                }
            }
            SetForegroundWindow(hwnd) != 0
        }
    }

    // Opening the GPUI panel is asynchronous. A minimized game is still
    // IsWindowVisible, even when the new panel already has focus.
    pub(super) fn present_panel(self, panel: Self) -> bool {
        if self == panel || !self.visible() || panel.pid != std::process::id() || !panel.visible()
            || !(self.focused() || panel.focused())
        {
            return false;
        }
        panel.square_panel_corners();
        // GPUI marks every popup as a non-fullscreen window. Follow its own
        // fullscreen transition for the DASH panel only, so the shell can
        // keep the taskbar behind it. Passive alerts retain normal placement.
        unsafe { RemovePropW(panel.hwnd as HWND, windows_sys::w!("NonRudeHWND")) };
        self.align_panel(panel) && (panel.visible_foreground() || panel.transfer_from(self, false))
    }

    // Only the interactive DASH surface covers the game's client. DWM's
    // automatic corner mask is independent of GPUI's transparent background.
    fn square_panel_corners(self) {
        if self.pid != std::process::id() || !self.valid() {
            return;
        }
        let preference = DWMWCP_DONOTROUND;
        unsafe {
            // Older Windows versions have no corner preference and are already square.
            DwmSetWindowAttribute(
                self.hwnd as HWND,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                std::ptr::from_ref(&preference).cast(),
                std::mem::size_of_val(&preference) as u32,
            );
        }
    }

    // Both endpoints must be converted: the game can use a different DPI
    // awareness mode from DASH, and GetWindowRect includes invisible borders.
    fn client_rect(self) -> Option<RECT> {
        let hwnd = self.hwnd as HWND;
        let mut r = RECT::default();
        if !self.visible() || unsafe { GetClientRect(hwnd, &mut r) } == 0 {
            return None;
        }
        let mut a = POINT { x: r.left, y: r.top };
        let mut b = POINT { x: r.right, y: r.bottom };
        if unsafe { ClientToScreen(hwnd, &mut a) } == 0
            || unsafe { ClientToScreen(hwnd, &mut b) } == 0
        {
            return None;
        }
        Some(RECT { left: a.x, top: a.y, right: b.x, bottom: b.y })
    }

    fn screen(self) -> Option<(HMONITOR, RECT, MONITORINFO)> {
        let client = self.client_rect()?;
        let id = unsafe { MonitorFromRect(&client, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        (unsafe { GetMonitorInfoW(id, &mut info) } != 0).then_some((id, client, info))
    }

    fn style(self) -> u32 {
        unsafe { GetWindowLongPtrW(self.hwnd as HWND, GWL_STYLE) as u32 }
    }

    // GPUI's initial WINDOWPLACEMENT can be adjusted by Windows or by
    // WM_DPICHANGED. Measure the final drawable client in physical pixels.
    // Only the DASH panel is moved, never the game or a passive notification.
    pub(super) fn align_panel(self, panel: Self) -> bool {
        if self == panel || panel.pid != std::process::id() {
            return false;
        }
        let Some((_, game, monitor)) = self.screen() else { return false };
        let Some(target) = panel_rect(game, &monitor, self.style()) else { return false };
        let hwnd = panel.hwnd as HWND;
        // A monitor change can update the non-client margins during SetWindowPos.
        for attempt in 0..=2 {
            let Some(client) = panel.client_rect() else { return false };
            if same_rect(client, target) {
                return true;
            }
            let mut outer = RECT::default();
            if attempt == 2 || unsafe { GetWindowRect(hwnd, &mut outer) } == 0 {
                return false;
            }
            let Some([x, y, w, h]) = fit_client(outer, client, target) else { return false };
            if unsafe {
                SetWindowPos(
                    hwnd, null_mut(), x, y, w, h,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                )
            } == 0 {
                return false;
            }
        }
        false
    }

    // A user who minimized the game or left the overlay should stay where
    // they are. Only restoring the main DASH window may undo minimization.
    pub(super) fn resume_from(self, panel: Self) -> bool {
        self.transfer_from(panel, false)
    }

    pub(super) fn close_game_from(self, source: Self) -> bool {
        if self.hwnd == 0 || self.pid == std::process::id() || !self.valid()
            || !self.game_surface() || unsafe { IsWindowEnabled(self.hwnd as HWND) } == 0
            || source.pid != std::process::id() || !source.visible_foreground()
        {
            return false;
        }
        unsafe { PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0) != 0 }
    }

    pub(super) fn options(self) -> Option<WindowOptions> {
        self.popup_options(Popup::Panel)
    }

    pub(super) fn reminder_options(self) -> Option<WindowOptions> {
        self.popup_options(Popup::Timer)
    }

    pub(super) fn message_options(self) -> Option<WindowOptions> {
        self.popup_options(Popup::Message)
    }

    fn popup_options(self, kind: Popup) -> Option<WindowOptions> {
        let (monitor_id, game, monitor) = self.screen()?;
        let (mut dpi_x, mut dpi_y) = (0, 0);
        let id = unsafe {
            // GPUI's Windows backend also converts coordinates with this monitor's
            // effective DPI. The game itself can be unaware of per-monitor DPI.
            if GetDpiForMonitor(monitor_id, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) < 0
                || dpi_x == 0
                || dpi_x != dpi_y
            {
                return None;
            }
            DisplayId::new(monitor_id as u64)
        };
        let scale = dpi_x as f32 / USER_DEFAULT_SCREEN_DPI as f32;
        let popup = place(game, &monitor, self.style(), scale, kind)?;
        Some(WindowOptions {
            kind: WindowKind::PopUp, // GPUI uses WS_EX_TOOLWINDOW | WS_EX_TOPMOST on Windows.
            // The fullscreen backdrop lets the game show through.
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            display_id: Some(id),
            titlebar: None,
            focus: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_bounds: Some(WindowBounds::Windowed(popup)),
            ..Default::default()
        })
    }
}

fn same_rect(a: RECT, b: RECT) -> bool {
    (a.left, a.top, a.right, a.bottom) == (b.left, b.top, b.right, b.bottom)
}

fn panel_rect(game: RECT, monitor: &MONITORINFO, style: u32) -> Option<RECT> {
    let screen = monitor.rcMonitor;
    let work = monitor.rcWork;
    let visible = RECT {
        left: game.left.max(screen.left),
        top: game.top.max(screen.top),
        right: game.right.min(screen.right),
        bottom: game.bottom.min(screen.bottom),
    };
    if visible.left >= visible.right || visible.top >= visible.bottom {
        return None;
    }
    // Some borderless games occupy exactly the maximized work area. In that
    // case the interactive backdrop must also cover the taskbar strip. Keep
    // smaller and ordinary framed games inside the visible game client.
    let fills_work = work.left < work.right && work.top < work.bottom
        && visible.left <= work.left && visible.top <= work.top
        && visible.right >= work.right && visible.bottom >= work.bottom;
    if style & (WS_CAPTION | WS_THICKFRAME) == 0 && fills_work {
        Some(screen)
    } else {
        Some(visible)
    }
}

// Account for asymmetric native frame margins, including a non-client row
// at the bottom. SetWindowPos takes the outer origin and size in screen pixels.
fn fit_client(outer: RECT, client: RECT, target: RECT) -> Option<[i32; 4]> {
    let edge = |desired: i32, frame: i32, actual: i32| {
        desired.checked_add(frame.checked_sub(actual)?)
    };
    let x = edge(target.left, outer.left, client.left)?;
    let y = edge(target.top, outer.top, client.top)?;
    let right = edge(target.right, outer.right, client.right)?;
    let bottom = edge(target.bottom, outer.bottom, client.bottom)?;
    let w = right.checked_sub(x)?;
    let h = bottom.checked_sub(y)?;
    (w > 0 && h > 0).then_some([x, y, w, h])
}

fn place(
    game: RECT,
    monitor: &MONITORINFO,
    style: u32,
    scale: f32,
    kind: Popup,
) -> Option<Bounds<Pixels>> {
    if !scale.is_finite() || scale <= 0. {
        return None;
    }
    if kind == Popup::Panel {
        let area = panel_rect(game, monitor, style)?;
        let w = area.right.checked_sub(area.left)?;
        let h = area.bottom.checked_sub(area.top)?;
        return (w > 0 && h > 0).then(|| {
            bounds(
                point(DevicePixels(area.left), DevicePixels(area.top)),
                size(DevicePixels(w), DevicePixels(h)),
            )
            .to_pixels(scale)
        });
    }
    let work = monitor.rcWork;
    if work.right <= work.left
        || work.bottom <= work.top
        || game.right <= game.left
        || game.bottom <= game.top
    {
        return None;
    }
    let device = |logical: f32| (logical * scale).round() as i32;
    let height = work.bottom - work.top;
    let (width, desired_height) = match kind {
        Popup::Timer => (device(308.), device(78.)),
        Popup::Message => (device(MESSAGE_WIDTH), device(MESSAGE_HEIGHT)),
        Popup::Panel => unreachable!(),
    };
    let w = width.min(work.right - work.left);
    let h = desired_height.min(height);
    let (x, y) = match kind {
        Popup::Panel => unreachable!(),
        Popup::Timer => (
            game.right.saturating_sub(w + device(24.)),
            game.top.saturating_add(device(24.)),
        ),
        Popup::Message => {
            // Stay over the game even when only part of its window is visible.
            // Work bounds exclude the taskbar on this particular monitor.
            let left = work.left.max(game.left);
            let top = work.top.max(game.top);
            let right = work.right.min(game.right);
            let bottom = work.bottom.min(game.bottom);
            if right - left < width || bottom - top < desired_height {
                return None;
            }
            let inset = device(MESSAGE_MARGIN);
            ((right - w - inset).max(left), (bottom - h - inset).max(top))
        }
    };
    let origin = point(
        DevicePixels(x.clamp(work.left, work.right - w)),
        DevicePixels(y.clamp(work.top, work.bottom - h)),
    );
    Some(bounds(origin, size(DevicePixels(w), DevicePixels(h))).to_pixels(scale))
}

pub(super) enum Signal {
    Conflict(bool),
    Bound(Weak<Bound>),
    Show(Weak<Bound>, Instant),
    Capture(Weak<Bound>),
}

/// Only a verified foreground game holds this token. F12 and Guide continue
/// to work when another application has reserved the overlay shortcut.
pub(super) struct Bound {
    pub session: Session,
    pub game: Surface,
    pub registered: Instant,
}

impl Bound {
    // Weak::ptr_eq alone still succeeds after the worker has released a
    // registration on Alt+Tab, until the UI processes the next Bound signal.
    pub(super) fn current(binding: &Weak<Self>, registered: &Weak<Self>) -> bool {
        Weak::ptr_eq(binding, registered) && binding.upgrade().is_some()
    }
}

struct Binding {
    id: i32,
}

impl Drop for Binding {
    fn drop(&mut self) {
        unsafe {
            UnregisterHotKey(null_mut(), self.id);
        }
    }
}

impl super::Launcher {
    pub(crate) fn foreground_dash_game(&self) -> bool {
        !self.rt.loading
            && self.rt.overlay.bound.upgrade().is_some_and(|active| {
                active.game.visible_foreground() && active.session.game(self).is_some()
            })
    }

    pub(crate) fn request_game_overlay(&self) -> bool {
        let overlay = &self.rt.overlay;
        !self.rt.prefs.disable_overlay
            && self.foreground_dash_game()
            && overlay.events.as_ref().is_some_and(|events| {
                events
                    .try_send((
                        overlay.watch.generation,
                        Signal::Show(overlay.bound.clone(), Instant::now()),
                    ))
                    .is_ok()
            })
    }
}

// Windows reserves F12 for the debugger, so RegisterHotKey cannot reliably
// own it. Observe only its down edge while a known game has the foreground.
// Never suppress the game's key, and ignore a key held across a focus change.
#[derive(Default)]
struct Shutter {
    down: Option<bool>,
}

impl Shutter {
    fn sample(&mut self, down: bool, modified: bool) -> bool {
        self.down.replace(down) == Some(false) && down && !modified
    }

    fn pressed(&mut self) -> bool {
        let down = |key| unsafe { GetAsyncKeyState(i32::from(key)) < 0 };
        let held = down(VK_F12);
        self.sample(
            held,
            held && [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
                .into_iter()
                .any(down),
        )
    }
}

// A game can keep its foreground HWND while its executable is temporarily
// inaccessible or its startup window changes into a playable surface.
#[derive(Default)]
struct FocusProbe {
    next: Option<(Instant, Duration)>,
}

impl FocusProbe {
    fn reset(&mut self, now: Instant) {
        self.next = Some((now, Duration::from_millis(150)));
    }

    fn resolve<'a>(
        &mut self,
        now: Instant,
        games: &'a [Candidate],
        executable: impl FnOnce() -> Option<PathBuf>,
        ready: impl FnOnce() -> bool,
    ) -> Option<&'a Session> {
        let (due, delay) = self.next?;
        if now < due {
            return None;
        }
        self.next = Some((now + delay, (delay * 2).min(Duration::from_millis(2400))));
        let path = executable()?;
        let session = select(games, &path);
        if session.is_some() && !ready() {
            return None;
        }
        // A known foreign executable or ambiguous match cannot become a
        // candidate until the focus or the watched games change.
        self.next = None;
        session
    }
}

pub(super) fn watch(
    updates: async_channel::Receiver<Watch>,
    events: async_channel::Sender<(u64, Signal)>,
) {
    // A previous registration can still have a WM_HOTKEY in the thread queue.
    // Allocate a fresh application ID on each registration, including after Alt+Tab.
    let mut id = 0x4441;
    while let Ok(watch) = updates.recv_blocking() {
        let mut previous = None;
        let mut probe = FocusProbe::default();
        let mut selected = None;
        let mut published = false;
        let mut shutter = Shutter::default();
        let mut binding: Option<Binding> = None;
        let mut retry = Instant::now();
        let mut conflict = false;
        let mut reported = false;
        let emit = |signal| events.try_send((watch.generation, signal)).is_ok();
        while !watch.games.is_empty() && !updates.is_closed() && updates.is_empty() {
            if events.is_closed() {
                return;
            }
            let focused = Surface::foreground().filter(|w| w.visible());
            if focused != previous {
                previous = focused;
                binding.take();
                selected = None;
                shutter = Shutter::default();
                published = false;
                conflict = false;
                retry = Instant::now();
                probe.reset(retry);
            }
            if let Some(window) =
                focused.filter(|w| selected.is_none() && w.pid != std::process::id())
            {
                let session = probe.resolve(
                    Instant::now(),
                    &watch.games,
                    || window.executable(),
                    || window.game_surface() && window.visible_foreground(),
                );
                selected = session.map(|session| {
                    Arc::new(Bound {
                        session: session.clone(),
                        game: window,
                        registered: Instant::now(),
                    })
                });
            }
            if let Some(active) = &selected {
                if !published && events.len() < 2 {
                    published = emit(Signal::Bound(Arc::downgrade(active)));
                }
                if shutter.pressed() && published && active.game.visible_foreground() {
                    emit(Signal::Capture(Arc::downgrade(active)));
                }
            }
            if let Some(active) = selected.as_ref().filter(|active| {
                binding.is_none() && Instant::now() >= retry && active.game.visible_foreground()
            }) {
                let (modifier, key) = watch.shortcut.keys();
                id = if id == 0xbfff { 1 } else { id + 1 };
                conflict = unsafe {
                    RegisterHotKey(null_mut(), id, MOD_NOREPEAT | modifier, key.into()) == 0
                };
                if conflict {
                    retry = Instant::now() + Duration::from_secs(2);
                } else {
                    let registration = Binding { id };
                    if !active.game.visible_foreground()
                        || !updates.is_empty()
                        || updates.is_closed()
                    {
                        continue;
                    }
                    binding = Some(registration);
                }
            }
            if conflict != reported && emit(Signal::Conflict(conflict)) {
                reported = conflict;
            }
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, null_mut(), WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }
                != 0
            {
                if message.message == WM_QUIT {
                    return;
                }
                if let Some(active) = selected.as_ref().filter(|_| {
                    binding
                        .as_ref()
                        .is_some_and(|b| message.wParam == b.id as usize)
                }) {
                    let pressed = Instant::now();
                    if pressed >= retry && active.game.visible_foreground() {
                        // Keep the registration until focus actually changes. The UI
                        // can then match a visible alert to this exact key press.
                        // If focus changes before dispatch, the weak token expires.
                        emit(Signal::Show(Arc::downgrade(active), pressed));
                        retry = pressed + Duration::from_millis(300);
                    }
                }
            }
            // Bound the delay for releasing on Alt+Tab, game exit or a settings change.
            let delay = if selected.is_some() { 16 } else { 150 };
            if unsafe {
                MsgWaitForMultipleObjectsEx(0, null(), delay, QS_HOTKEY, MWMO_INPUTAVAILABLE)
            } == WAIT_FAILED
            {
                return;
            }
        }
        // Drop the binding on this thread before waiting for a new game or shortcut.
    }
}

#[cfg(test)]
mod native;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    fn probe_game() -> Candidate {
        Candidate {
            session: Session { profile: 42, uid: "fixture".into(), store: Store::Steam },
            path: r"d:\games\fixture".into(),
            exact: false,
            fallback_dir: None,
        }
    }

    #[::core::prelude::v1::test]
    fn same_foreground_recovers_after_missing_path_and_rechecks_focus() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let games = [probe_game()];
        let game = || Some(games[0].path.join("game.exe"));
        let mut probe = FocusProbe::default();
        probe.reset(start);
        assert!(probe.resolve(start, &games, || None, || panic!()).is_none());
        assert!(probe.resolve(at(149), &games, || panic!(), || true).is_none());
        assert!(probe.resolve(at(150), &games, game, || false).is_none());
        assert!(probe.resolve(at(449), &games, || panic!(), || true).is_none());
        assert!(probe.resolve(at(450), &games, game, || true) == Some(&games[0].session));
        assert!(probe.resolve(at(5000), &games, || panic!(), || true).is_none());

        // The first sample only arrives after the game is identified.
        let mut shutter = Shutter::default();
        assert!(!shutter.sample(true, false));
        assert!(!shutter.sample(false, false));
        assert!(shutter.sample(true, false));
    }

    #[::core::prelude::v1::test]
    fn probe_backs_off_until_focus_changes_and_skips_known_foreign_windows() {
        let start = Instant::now();
        let games = [probe_game()];
        let mut probe = FocusProbe::default();
        probe.reset(start);
        let mut attempts = Vec::new();
        for ms in (0..=7200).step_by(150) {
            let _ = probe.resolve(
                start + Duration::from_millis(ms),
                &games,
                || {
                    attempts.push(ms);
                    None
                },
                || panic!(),
            );
        }
        assert_eq!(attempts, [0, 150, 450, 1050, 2250, 4650, 7050]);
        let changed = start + Duration::from_millis(7201);
        probe.reset(changed);
        let foreign = || Some(PathBuf::from(r"d:\tools\editor.exe"));
        assert!(probe.resolve(changed, &games, foreign, || panic!()).is_none());
        let later = changed + Duration::from_secs(30);
        assert!(probe.resolve(later, &games, || panic!(), || true).is_none());
        probe.reset(later);
        let game = || Some(games[0].path.join("game.exe"));
        assert!(probe.resolve(later, &games, game, || true).is_some());
    }

    #[::core::prelude::v1::test]
    fn a_queued_request_expires_even_before_the_new_foreground_is_published() {
        let make = || Arc::new(Bound {
            session: Session { profile: 42, uid: "fixture".into(), store: Store::Steam },
            game: Surface::PREVIEW,
            registered: Instant::now(),
        });
        let first = make();
        let queued = Arc::downgrade(&first);
        let registered = queued.clone();
        assert!(Bound::current(&queued, &registered));
        let refocused = make();
        assert!(!Bound::current(&queued, &Arc::downgrade(&refocused)));
        drop(first);
        assert!(Weak::ptr_eq(&queued, &registered));
        assert!(!Bound::current(&queued, &registered));
        let fresh = Arc::downgrade(&refocused);
        assert!(Bound::current(&fresh, &fresh));
    }

    #[::core::prelude::v1::test]
    fn f12_only_fires_on_an_unmodified_press_in_the_current_game() {
        let mut key = Shutter::default();
        assert!(!key.sample(true, false)); // held when the game gains focus
        assert!(!key.sample(false, false));
        assert!(!key.sample(true, true)); // modified chord
        assert!(!key.sample(true, false)); // releasing Ctrl first is still the same press
        assert!(!key.sample(false, false));
        assert!(key.sample(true, false));
        assert!(!key.sample(true, false));
        assert!(!key.sample(false, false));
        assert!(key.sample(true, false));
    }

    #[::core::prelude::v1::test]
    fn shortcut_cycle_matches_native_keys_panel_and_saved_value() {
        let mut shortcut = Shortcut::default();
        assert_eq!(shortcut, Shortcut::ShiftTab);
        for (label, key, saved, modifier, vk) in [
            ("Shift + Tab", "shift-tab", "shift_tab", MOD_SHIFT, VK_TAB),
            ("Ctrl + F2", "ctrl-f2", "ctrl_f2", MOD_CONTROL, VK_F2),
            ("Alt + F2", "alt-f2", "alt_f2", MOD_ALT, VK_F2),
            ("Shift + F2", "shift-f2", "shift_f2", MOD_SHIFT, VK_F2),
        ] {
            assert_eq!(shortcut.label(), label);
            assert_eq!(shortcut.keys(), (modifier, vk));
            let key = Keystroke::parse(key).unwrap();
            assert!(shortcut.matches(&key));
            assert!(!shortcut.next().matches(&key));
            for other in ["f2", "tab", "ctrl-shift-f2", "alt-shift-tab", "win-f2"] {
                assert!(!shortcut.matches(&Keystroke::parse(other).unwrap()));
            }
            let value = serde_json::to_value(shortcut).unwrap();
            assert_eq!(value, saved);
            assert_eq!(serde_json::from_value::<Shortcut>(value).unwrap(), shortcut);
            shortcut = shortcut.next();
        }
        assert_eq!(shortcut, Shortcut::ShiftTab);
    }

    #[::core::prelude::v1::test]
    fn bad_shortcut_does_not_reset_the_profile() {
        for input in ["null", "17", "{}", "[]", "false", r#""win_tab""#] {
            let raw = format!(r#"{{"overlay_shortcut":{input},"overlay_messages":true}}"#);
            let prefs: crate::library::Prefs = serde_json::from_str(&raw).unwrap();
            assert_eq!(prefs.overlay_shortcut, Shortcut::ShiftTab);
            assert!(prefs.overlay_messages);
        }
    }

    #[::core::prelude::v1::test]
    fn dedicated_pirated_game_dir_matches_child_executables_while_shared_folders_stay_exact() {
        let game = crate::fixtures::library().remove(0);
        let dedicated = Candidate::new(
            1,
            &game,
            &Launch {
                target: Target::File(r"D:\Games\PiratedGame\Launcher.exe".into()),
                dir: r"D:\Games\PiratedGame".into(),
                bytes: 1,
            },
        )
        .unwrap();
        let desktop = Candidate::new(
            1,
            &game,
            &Launch {
                target: Target::File(r"C:\Users\me\Desktop\game.exe".into()),
                dir: r"C:\Users\me\Desktop".into(),
                bytes: 1,
            },
        )
        .unwrap();
        assert!(is_dedicated_game_dir(Path::new(r"D:\Games\PiratedGame")));
        assert!(!is_dedicated_game_dir(Path::new(r"C:\Users\me\Desktop")));
        assert!(!is_dedicated_game_dir(Path::new(r"C:\Tools")));
        assert!(!is_dedicated_game_dir(Path::new(r"D:\Games")));
        assert!(dedicated.covers(Path::new(r"d:\games\piratedgame\binaries\win64\game.exe")));
        assert!(!dedicated.covers(Path::new(r"d:\games\othergame\game.exe")));
        assert!(desktop.covers(Path::new(r"c:\users\me\desktop\game.exe")));
        assert!(!desktop.covers(Path::new(r"c:\users\me\desktop\notepad.exe")));
    }

    #[::core::prelude::v1::test]
    fn foreground_matching_respects_folders_and_local_files() {
        let game = crate::fixtures::library().remove(0);
        let make = |target, dir: &str| {
            Candidate::new(
                1,
                &game,
                &Launch {
                    target,
                    dir: dir.into(),
                    bytes: 1,
                },
            )
        };
        assert!(make(Target::Steam(7), r"C:\").is_none());
        assert!(make(Target::Steam(7), "relative").is_none());
        assert!(make(Target::Steam(7), r"D:\app\..").is_none());
        let games = [
            make(Target::Steam(7), r"D:\Games\App").unwrap(),
            make(Target::Epic("id".into()), r"D:\Games\App\Nested").unwrap(),
            make(Target::File(r"C:\Tools\game.exe".into()), r"C:\Tools").unwrap(),
        ];
        let ambiguous = make(Target::Epic("id".into()), r"D:\Games\App\").unwrap();
        let exe = Path::new(r"D:\Games\App\x.exe");
        for candidates in [
            [games[0].clone(), ambiguous.clone(), games[0].clone()],
            [ambiguous.clone(), games[0].clone(), games[0].clone()],
        ] {
            assert!(select(&candidates, exe).is_none());
            assert!(suppress_desktop(candidates.into_iter(), Some(exe)));
        }
        assert!(suppress_desktop(games.iter().cloned(), None));
        assert!(suppress_desktop(std::iter::empty(), Some(exe)));
        assert!(!suppress_desktop(
            games.iter().cloned(),
            Some(Path::new(r"C:\Tools\editor.exe"))
        ));
        let direct = make(Target::File(exe.to_owned()), r"D:\Games\App").unwrap();
        let candidates = [
            games[0].clone(),
            ambiguous,
            games[1].clone(),
            direct.clone(),
            direct,
        ];
        assert_eq!(select(&candidates, exe).unwrap().store, Store::Local);
        assert_eq!(
            select(&candidates, Path::new(r"D:\Games\App\Nested\x.exe"))
                .unwrap()
                .store,
            Store::Epic
        );
        let store = |path: &str| select(&games, Path::new(path)).map(|s| s.store);
        assert_eq!(store(r"\\?\D:\GAMES\app\bin\a.exe"), Some(Store::Steam));
        assert_eq!(store(r"D:\Games\App\Nested\x.exe"), Some(Store::Epic));
        assert_eq!(store(r"D:\Games\App2\a.exe"), None);
        assert_eq!(store(r"D:\Games\App\..\a.exe"), None);
        assert_eq!(store(r"C:\tools\game.exe"), Some(Store::Local));
        assert_eq!(store(r"C:\tools\other.exe"), None);
    }

    fn monitor(screen: RECT, work: RECT) -> MONITORINFO {
        MONITORINFO { rcMonitor: screen, rcWork: work, ..Default::default() }
    }

    #[::core::prelude::v1::test]
    fn panel_and_game_relative_alerts_at_150_percent() {
        let work = RECT {
            left: -2560,
            top: -200,
            right: 0,
            bottom: 1200,
        };
        let game = RECT {
            left: -2000,
            top: -50,
            right: -200,
            bottom: 1050,
        };
        for (kind, expected) in [
            (Popup::Panel, [-2000, -50, 1800, 1100]),
            (Popup::Timer, [-698, -14, 462, 117]),
            (Popup::Message, [-686, 909, 462, 117]),
        ] {
            let b = place(game, &monitor(work, work), 0, 1.5, kind)
                .unwrap()
                .to_device_pixels(1.5);
            assert_eq!(
                [b.left().0, b.top().0, b.size.width.0, b.size.height.0],
                expected
            );
        }
    }

    #[::core::prelude::v1::test]
    fn chat_keeps_a_margin_above_the_taskbar_and_never_spills_out_of_the_game() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let game = RECT {
            right: 120,
            bottom: 1080,
            ..work
        };
        let display = monitor(RECT { bottom: 1080, ..work }, work);
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let popup = place(game, &display, 0, scale, Popup::Message)
                .unwrap()
                .to_device_pixels(scale);
            let gap = (16. * scale) as i32;
            assert_eq!(popup.right().0, work.right - gap);
            assert_eq!(popup.bottom().0, work.bottom - gap);
        }
        let small = RECT {
            left: -308,
            top: 962,
            ..game
        };
        let popup = place(small, &display, 0, 1., Popup::Message)
            .unwrap()
            .to_device_pixels(1.);
        assert_eq!((popup.left().0, popup.top().0), (small.left, small.top));
        assert!(place(small, &display, 0, 1.25, Popup::Message).is_none());
        assert!(place(RECT { left: 10, ..game }, &display, 0, 1., Popup::Message).is_none());
    }

    #[::core::prelude::v1::test]
    fn panel_is_clamped_to_the_games_monitor() {
        for [left, top, right, bottom] in [
            [-1922, -151, -2, 929],
            [1921, -1150, 3841, -70],
            [0, 0, 410, 445],
        ] {
            let work = RECT {
                left,
                top,
                right,
                bottom,
            };
            let display = monitor(work, work);
            for scale in [1., 1.25, 1.5, 1.75, 2.] {
                for kind in [Popup::Panel, Popup::Timer] {
                    for offset in [-800, -100, 100, 800] {
                        let game = RECT {
                            left: left + offset,
                            top: top + offset,
                            right: right + offset,
                            bottom: bottom + offset,
                        };
                        let popup = place(game, &display, 0, scale, kind);
                        if kind == Popup::Panel && offset.abs() >= (right - left).min(bottom - top) {
                            assert!(popup.is_none());
                            continue;
                        }
                        let b = popup.unwrap().to_device_pixels(scale);
                        assert!(b.left().0 >= left && b.right().0 <= right);
                        assert!(b.top().0 >= top && b.bottom().0 <= bottom);
                        if kind == Popup::Panel {
                            assert_eq!(
                                [b.left().0, b.top().0, b.right().0, b.bottom().0],
                                [
                                    left.max(game.left), top.max(game.top),
                                    right.min(game.right), bottom.min(game.bottom),
                                ]
                            );
                        }
                    }
                }
            }
            assert!(place(work, &MONITORINFO::default(), 0, 1., Popup::Panel).is_none());
            assert!(place(RECT::default(), &display, 0, 1., Popup::Timer).is_none());
        }
    }

    #[::core::prelude::v1::test]
    fn panel_uses_physical_screen_edges_only_for_fullscreen_or_borderless_games() {
        use windows_sys::Win32::UI::WindowsAndMessaging::WS_POPUP;
        // Odd dimensions and a monitor above and to the left of the primary.
        let screen = RECT { left: -2561, top: -1445, right: -2, bottom: -6 };
        let small = RECT { left: -2311, top: -1112, right: -1642, bottom: -619 };
        for work in [
            RECT { bottom: -69, ..screen },
            RECT { top: -1382, ..screen },
            RECT { left: -2498, ..screen },
            RECT { right: -65, ..screen },
        ] {
            let display = monitor(screen, work);
            for (game, style, expected) in [
                (screen, WS_POPUP, screen),
                (screen, WS_THICKFRAME, screen),
                (work, WS_POPUP, screen),
                (work, WS_CAPTION, work),
                (small, WS_POPUP, small),
                (small, WS_CAPTION | WS_THICKFRAME, small),
            ] {
                for scale in [1., 1.25, 1.5, 1.75, 2., 2.25] {
                    let b = place(game, &display, style, scale, Popup::Panel)
                        .unwrap()
                        .to_device_pixels(scale);
                    assert_eq!(
                        [b.left().0, b.top().0, b.right().0, b.bottom().0],
                        [expected.left, expected.top, expected.right, expected.bottom]
                    );
                }
            }
        }
    }

    #[::core::prelude::v1::test]
    fn panel_corrects_the_client_after_native_work_area_or_dpi_adjustment() {
        let target = RECT { left: -1920, top: -240, right: 0, bottom: 840 };
        let client = RECT { bottom: 792, ..target };
        assert_eq!(fit_client(client, client, target), Some([-1920, -240, 1920, 1080]));
        // The native frame has a bottom row but no matching row at the top.
        let outer = RECT { left: -1921, top: -240, right: 1, bottom: 793 };
        assert_eq!(fit_client(outer, client, target), Some([-1921, -240, 1922, 1081]));
        let moved = RECT { left: 120, top: 50, right: 920, bottom: 650 };
        assert_eq!(fit_client(outer, client, moved), Some([119, 50, 802, 601]));
        assert_eq!(fit_client(moved, moved, moved), Some([120, 50, 800, 600]));
    }
}
