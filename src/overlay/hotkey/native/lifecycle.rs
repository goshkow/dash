//! No desktop switch, input simulation, game, or global shortcut registration.
//! Window activation only takes place between fixtures on a private desktop.
use super::*;
use windows_sys::Win32::{
    System::{
        StationsAndDesktops::{
            CloseDesktop, CreateDesktopW, GetThreadDesktop, GetUserObjectInformationW,
            OpenDesktopW, SetThreadDesktop, DESKTOP_CREATEWINDOW, DESKTOP_READOBJECTS,
            DESKTOP_WRITEOBJECTS, HDESK, UOI_NAME,
        },
        Threading::GetCurrentThreadId,
    },
    UI::{
        Input::KeyboardAndMouse::{GetActiveWindow, IsWindowEnabled, SetActiveWindow},
        WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOWMINNOACTIVE, WS_EX_TOPMOST},
    },
};

pub(super) struct Desktop {
    previous: HDESK,
    test: HDESK,
}

impl Desktop {
    pub(super) fn open(name: &str) -> Self {
        Self::attach(name, false)
    }

    fn attach(name: &str, create: bool) -> Self {
        assert!(name.starts_with("DashOverlayQA-"));
        let name: Vec<_> = name.encode_utf16().chain([0]).collect();
        let access = DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS;
        unsafe {
            let id = GetCurrentThreadId();
            let previous = GetThreadDesktop(id);
            assert!(!previous.is_null());
            let test = if create {
                CreateDesktopW(name.as_ptr(), null(), null(), 0, access, null())
            } else {
                OpenDesktopW(name.as_ptr(), 0, 0, access)
            };
            assert!(
                !test.is_null(),
                "desktop: {}",
                std::io::Error::last_os_error()
            );
            let guard = Self { previous, test };
            assert_ne!(
                SetThreadDesktop(test),
                0,
                "{}",
                std::io::Error::last_os_error()
            );
            // Fail closed before creating any windows. Do not rely on two
            // desktop handles having the same numeric value.
            let mut actual = [0u16; 128];
            assert_ne!(
                GetUserObjectInformationW(
                    GetThreadDesktop(id),
                    UOI_NAME,
                    actual.as_mut_ptr().cast(),
                    std::mem::size_of_val(&actual) as u32,
                    null_mut(),
                ),
                0
            );
            assert_eq!(&actual[..name.len()], name.as_slice());
            guard
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            SetThreadDesktop(self.previous);
            CloseDesktop(self.test);
        }
    }
}

impl Fixture {
    fn show(style: u32, x: i32, y: i32, width: i32, height: i32) -> Self {
        let window = Self(unsafe {
            CreateWindowExW(
                style,
                windows_sys::w!("STATIC"),
                null(),
                WS_POPUP,
                x,
                y,
                width,
                height,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        });
        assert!(!window.0.is_null(), "{}", std::io::Error::last_os_error());
        assert_ne!(
            unsafe {
                SetWindowPos(
                    window.0,
                    null_mut(),
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            },
            0
        );
        window
    }

    fn popup(owner: Surface, reminder: bool) -> Self {
        let options = if reminder {
            owner.reminder_options()
        } else {
            owner.options()
        }
        .unwrap();
        let monitor = unsafe { MonitorFromWindow(owner.hwnd as HWND, MONITOR_DEFAULTTONEAREST) };
        let (mut dpi_x, mut dpi_y) = (0, 0);
        assert_eq!(
            unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) },
            0
        );
        let rect = options
            .window_bounds
            .unwrap()
            .get_bounds()
            .to_device_pixels(dpi_x as f32 / USER_DEFAULT_SCREEN_DPI as f32);
        let popup = Self::show(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            rect.left().0,
            rect.top().0,
            rect.size.width.0,
            rect.size.height.0,
        );
        let mut actual = RECT::default();
        assert_ne!(unsafe { GetWindowRect(popup.0, &mut actual) }, 0);
        assert_eq!(
            (actual.left, actual.top, actual.right, actual.bottom),
            (rect.left().0, rect.top().0, rect.right().0, rect.bottom().0)
        );
        popup
    }

    fn foreground_for_thread(&self) {
        unsafe { SetActiveWindow(self.0) };
        assert_eq!(unsafe { GetActiveWindow() }, self.0);
    }
}

#[::core::prelude::v1::test]
#[ignore = "isolated Win32 desktop and a second process for executable matching"]
fn native_overlay_game_panel_lifecycle() {
    let name = format!(
        "DashOverlayQA-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    );
    let _desktop = Desktop::attach(&name, true);
    // The launcher can see a splash first. A larger game client can appear
    // before that splash is destroyed, even with no foreground change.
    let splash = Fixture::show(0, 40, 48, 320, 180);
    verify_process(Surface::identify(splash.0).unwrap(), Some(&name));
    let owner = Fixture::show(0, 24, 32, 960, 640);
    let game = Surface::identify(owner.0).unwrap();
    assert!(game.visible());
    verify_process(game, Some(&name));
    drop(splash);
    owner.foreground_for_thread();

    // Exercise DASH's actual desktop placement and mouse handler without
    // presenting a window on the interactive desktop or touching a chat.
    let popup = Fixture::show(0, 0, 0, 1, 1);
    unsafe { ShowWindow(popup.0, SW_HIDE) };
    crate::messenger::check_desktop_popup(popup.0);
    assert_eq!(unsafe { GetActiveWindow() }, owner.0);
    drop(popup);
    assert_eq!(unsafe { GetActiveWindow() }, owner.0);

    let notice = Fixture::popup(game, true);
    assert!(Surface::identify(notice.0).unwrap().disable_activation());
    assert_eq!(unsafe { IsWindowEnabled(notice.0) }, 0);
    assert_eq!(unsafe { GetActiveWindow() }, owner.0);
    drop(notice);

    let window = Fixture::popup(game, false);
    let panel = Surface::identify(window.0).unwrap();
    let corners = |hwnd| {
        let mut value = 0i32;
        let result = unsafe {
            windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                std::ptr::from_mut(&mut value).cast(),
                std::mem::size_of_val(&value) as u32,
            )
        };
        (result >= 0).then_some(value)
    };
    let original = corners(owner.0);
    let supported = corners(window.0).is_some();
    panel.square_panel_corners();
    if supported {
        assert_eq!(corners(window.0), Some(DWMWCP_DONOTROUND));
        println!("DWM confirmed square overlay corners");
    }
    assert_eq!(corners(owner.0), original);
    assert_eq!(unsafe { GetActiveWindow() }, owner.0);
    // On non-input desktops Windows can expose only the thread's active
    // window. In that case explicitly exercise the denied foreground path.
    if game.visible_foreground() {
        assert!(game.present_panel(panel) && panel.visible_foreground());
        assert!(game.resume_from(panel) && game.visible_foreground());
        println!("native foreground handoff and return verified");
    } else {
        assert!(!game.present_panel(panel));
        window.foreground_for_thread();
        assert!(!game.resume_from(panel));
        owner.foreground_for_thread();
        println!("inactive desktop denied foreground, local activation and return verified");
    }

    window.foreground_for_thread();
    let other = Fixture::show(0, 0, 0, 300, 240);
    other.foreground_for_thread();
    assert!(!game.resume_from(panel) && !game.present_panel(panel));
    assert_eq!(unsafe { GetActiveWindow() }, other.0);
    drop(other);

    window.foreground_for_thread();
    unsafe { ShowWindow(owner.0, SW_SHOWMINNOACTIVE) };
    assert!(game.valid() && !game.visible());
    verify_process(game, Some(&name));
    assert!(!game.resume_from(panel) && !game.present_panel(panel));
    assert!(game.options().is_none() && game.reminder_options().is_none());
    unsafe { ShowWindow(owner.0, SW_RESTORE) };
    assert!(game.visible() && game.options().is_some());
    unsafe { ShowWindow(owner.0, SW_HIDE) };
    assert!(!game.valid() && !game.present_panel(panel));
    drop(owner);
    assert!(!game.valid() && !game.resume_from(panel));
    drop(window);
    assert!(!panel.valid());
}
