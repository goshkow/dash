//! Explicit Win32 smoke tests. The bounds fixture is transparent and offscreen.
//! The lifecycle fixture runs on a private desktop. A second process checks both.
use super::*;
use std::{env, os::windows::process::CommandExt, process::Command};
use windows_sys::Win32::{
    Graphics::Gdi::MonitorFromWindow,
    System::{LibraryLoader::GetModuleHandleW, Threading::CREATE_NO_WINDOW},
    UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetSystemMetrics, SetLayeredWindowAttributes, SetWindowPos,
        HWND_BOTTOM, LWA_ALPHA, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW, WS_DISABLED, WS_EX_LAYERED,
        WS_EX_TOOLWINDOW, WS_POPUP,
    },
};

mod lifecycle;

const HWND_VAR: &str = "DASH_OVERLAY_FIXTURE_HWND";
const PID_VAR: &str = "DASH_OVERLAY_FIXTURE_PID";
const DESKTOP_VAR: &str = "DASH_OVERLAY_FIXTURE_DESKTOP";

struct Fixture(HWND);

impl Drop for Fixture {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

#[::core::prelude::v1::test]
#[ignore = "creates an offscreen Win32 window and a second test process"]
fn native_overlay_target_and_bounds() {
    if let Ok(handle) = env::var(HWND_VAR) {
        let _desktop = env::var(DESKTOP_VAR)
            .ok()
            .map(|name| lifecycle::Desktop::open(&name));
        let surface = Surface::identify(handle.parse::<isize>().unwrap() as HWND).unwrap();
        assert_eq!(
            surface.pid,
            env::var(PID_VAR).unwrap().parse::<u32>().unwrap()
        );
        assert_ne!(surface.pid, std::process::id());
        let candidate = Candidate::new(
            1,
            &crate::fixtures::library()[0],
            &Launch {
                target: Target::File(env::current_exe().unwrap()),
                dir: PathBuf::new(),
                bytes: 1,
            },
        )
        .unwrap();
        let path = surface.executable().unwrap();
        let session = select(std::slice::from_ref(&candidate), &path);
        assert!(session == Some(&candidate.session));
        let candidates = std::slice::from_ref(&candidate);
        // The isolated desktop simulates the game. The offscreen bounds
        // fixture deliberately has WS_EX_TOOLWINDOW, like an auxiliary panel.
        let playable = env::var_os(DESKTOP_VAR).is_some();
        assert_eq!(surface.game_surface(), playable);
        assert_eq!(surface.launch_target(&candidate, candidates), playable);
        if playable {
            assert!(Surface::launch_window(&candidate, candidates) == Some(surface));
            assert!(!surface.activate_from(Surface::PREVIEW));
        }
        assert_eq!(
            surface.verified_window(&candidate.session, candidates),
            playable
        );
        assert_eq!(
            surface.matches_game(&candidate.session, candidates),
            playable && surface.visible()
        );
        // A stale DASH action cannot send WM_CLOSE or activate the fixture.
        assert!(!surface.close_game_from(Surface::PREVIEW));
        assert!(!surface.show_game_inactive(Surface::PREVIEW));
        let mut wrong_profile = candidate.session.clone();
        wrong_profile.profile += 1;
        assert!(!surface.verified_window(&wrong_profile, candidates));
        assert!(!surface.verified_window(&candidate.session, &[]));
        assert!(select(
            std::slice::from_ref(&candidate),
            &path.with_extension("other")
        )
        .is_none());
        println!("matched native fixture");
        return;
    }

    let (left, top, right, bottom) = unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        (
            x - 1024,
            y - 1024,
            x + GetSystemMetrics(SM_CXVIRTUALSCREEN) + 32,
            y + GetSystemMetrics(SM_CYVIRTUALSCREEN) + 32,
        )
    };
    let fixture = Fixture(unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            windows_sys::w!("STATIC"),
            null(),
            WS_POPUP | WS_DISABLED,
            left,
            top,
            800,
            600,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    });
    let hwnd = fixture.0;
    let surface = Surface::identify(hwnd).unwrap();
    assert!(surface.options().is_none());
    assert_ne!(
        unsafe { SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA) },
        0
    );

    for (x, y) in [(left, top), (right, bottom)] {
        assert_ne!(
            unsafe {
                SetWindowPos(
                    hwnd,
                    HWND_BOTTOM,
                    x,
                    y,
                    800,
                    600,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            },
            0
        );
        assert!(surface.visible());
        assert!(
            surface.executable().is_none(),
            "must reject DASH's own HWND"
        );
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        assert_ne!(unsafe { GetMonitorInfoW(monitor, &mut info) }, 0);
        let (mut dpi_x, mut dpi_y) = (0, 0);
        assert_eq!(
            unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) },
            0
        );
        let scale = dpi_x as f32 / USER_DEFAULT_SCREEN_DPI as f32;
        let work = info.rcWork;
        // A completely offscreen game cannot host an interactive panel.
        assert!(surface.options().is_none() && surface.message_options().is_none());
        let options = surface.reminder_options().unwrap();
        assert_eq!(options.kind, WindowKind::PopUp);
        assert!(!options.focus && !options.is_resizable);
        assert_eq!(options.display_id.map(u64::from), Some(monitor as u64));
        let b = options
            .window_bounds
            .unwrap()
            .get_bounds()
            .to_device_pixels(scale);
        assert!(b.size.width.0 > 0 && b.size.height.0 > 0);
        if x == left {
            assert_eq!((b.left().0, b.top().0), (work.left, work.top));
        } else {
            assert_eq!((b.right().0, b.bottom().0), (work.right, work.bottom));
        }
    }

    verify_process(surface, None);
    drop(fixture);
    assert!(surface.options().is_none() && surface.reminder_options().is_none());
}

fn verify_process(surface: Surface, desktop: Option<&str>) {
    let mut command = Command::new(env::current_exe().unwrap());
    command.env_remove(DESKTOP_VAR);
    if let Some(name) = desktop {
        command.env(DESKTOP_VAR, name);
    }
    let child = command
        .args([
            "native_overlay_target_and_bounds",
            "--ignored",
            "--nocapture",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .env(HWND_VAR, surface.hwnd.to_string())
        .env(PID_VAR, surface.pid.to_string())
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(String::from_utf8_lossy(&child.stdout).contains("matched native fixture"));
}
