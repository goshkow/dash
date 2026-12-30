//! Elect one UI process per Windows session before starting GPUI.
mod tray;

use crate::shortcut::{Request, Ticket};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WAIT_ABANDONED,
        WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
    },
    System::Threading::{
        CreateMutexW, OpenMutexW, OpenProcess, QueryFullProcessImageNameW,
        ReleaseMutex, WaitForSingleObject, MUTEX_MODIFY_STATE, PROCESS_QUERY_LIMITED_INFORMATION,
        SYNCHRONIZATION_SYNCHRONIZE,
    },
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const INSTANCE: &str = r"Local\DASH.Launcher.6ee008ff";
const STARTUP: Duration = Duration::from_secs(2);
// The ten 2s Cloud polls include the 8s silence check. Even a result on
// the last poll needs up to 3s for quota, 2s for the final idle check and
// time for Steam to exit. Allow 1s for dispatch and timer scheduling.
pub(crate) const SHUTDOWN_GRACE: Duration = Duration::from_secs(10 * 2 + 3 + 2 + 1)
    .saturating_add(crate::native::steam_client::SHUTDOWN_TIMEOUT);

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

// The singleton remains session-wide. A shutdown hint is specific to the
// executable whose window we would have restored, including its install path.
fn marker_name(exe: &std::ffi::OsStr) -> Vec<u16> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    exe.to_ascii_lowercase().hash(&mut hash);
    format!(r"Local\DASH.Launcher.Closing.v2.6ee008ff.{:016x}", hash.finish())
        .encode_utf16()
        .chain([0])
        .collect()
}

fn closing_name() -> Option<&'static [u16]> {
    static NAME: OnceLock<Option<Vec<u16>>> = OnceLock::new();
    NAME.get_or_init(|| std::env::current_exe().ok().map(|exe| marker_name(exe.as_os_str())))
        .as_deref()
}

struct Marker(OwnedHandle);

impl Drop for Marker {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

// Only the elected owner has this guard. The UI thread marks final close,
// and the same thread keeps ownership through synchronous Steam cleanup.
#[derive(Default)]
pub(crate) struct Shutdown(std::cell::OnceCell<Option<Marker>>);

impl Shutdown {
    pub(crate) fn begin(&self) {
        self.0.get_or_init(|| unsafe {
            let handle = CreateMutexW(std::ptr::null(), 1, closing_name()?.as_ptr());
            let error = GetLastError();
            if handle.is_null() {
                return None;
            }
            let guard = OwnedHandle::from_raw_handle(handle);
            if error == ERROR_ALREADY_EXISTS
                && !matches!(WaitForSingleObject(handle, 0), WAIT_OBJECT_0 | WAIT_ABANDONED)
            {
                return None;
            }
            Some(Marker(guard))
        });
    }
}

fn closing() -> bool {
    let Some(name) = closing_name() else { return false };
    unsafe {
        let handle = OpenMutexW(
            SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE, 0, name.as_ptr(),
        );
        if handle.is_null() {
            return false;
        }
        // A probe can briefly keep an old handle alive after the owner has
        // exited. Only a mutex currently held by another thread is a signal.
        let status = WaitForSingleObject(handle, 0);
        if matches!(status, WAIT_OBJECT_0 | WAIT_ABANDONED) {
            ReleaseMutex(handle);
        }
        CloseHandle(handle);
        status == WAIT_TIMEOUT
    }
}

const MARK: *const u16 = windows_sys::w!("DASH.Launcher.MainWindow.6ee008ff");
const PLAY_READY: *const u16 = windows_sys::w!("DASH.Launcher.PlayTicket.v1.6ee008ff");

static REQUESTS: OnceLock<async_channel::Sender<Request>> = OnceLock::new();

fn play_message() -> u32 {
    unsafe { RegisterWindowMessageW(windows_sys::w!("DASH.PlayTicket.v1.6ee008ff")) }
}

fn restore_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe {
        RegisterWindowMessageW(windows_sys::w!("DASH.Restore.v1.6ee008ff"))
    })
}

unsafe fn owns_main(hwnd: HWND) -> bool {
    let mut pid = 0;
    !hwnd.is_null()
        && GetWindowThreadProcessId(hwnd, &mut pid) != 0
        && pid == std::process::id()
        && GetPropW(hwnd, MARK) == hwnd
        && GetPropW(hwnd, PLAY_READY) == hwnd
}

pub(crate) fn park(handle: isize) -> bool {
    let hwnd = handle as HWND;
    unsafe {
        // Never hide the window unless Explorer has a working way back.
        if !owns_main(hwnd) || restore_message() == 0 || !tray::add(hwnd) {
            return false;
        }
        if ShowWindowAsync(hwnd, SW_HIDE) == 0 {
            tray::remove(hwnd);
            return false;
        }
        true
    }
}

pub(crate) fn parked(handle: isize) -> bool {
    let hwnd = handle as HWND;
    unsafe { tray::active(hwnd) && owns_main(hwnd) }
}

thread_local! {
    static TRAY_EXIT: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

// The native caption and a close click can both produce WM_CLOSE. Only a
// separate menu command may quit while the window is parked.
pub(crate) fn take_tray_exit(handle: isize) -> bool {
    handle != 0 && TRAY_EXIT.get() == handle && TRAY_EXIT.take() == handle
}

// Scope consent to the synchronous close sent by the menu, never to the
// next queued WM_CLOSE (which may belong to a second click on the caption).
fn dispatch_tray_exit(handle: isize, close: impl FnOnce()) {
    TRAY_EXIT.set(handle);
    close();
    TRAY_EXIT.set(0);
}

fn show_command(minimized: bool) -> SHOW_WINDOW_CMD {
    if minimized {
        SW_RESTORE
    } else {
        SW_SHOWNOACTIVATE
    }
}

fn restored(visible: bool, minimized: bool) -> bool {
    visible && !minimized
}

// WM_SHOWWINDOW runs before the transition completes. Keep a working
// Explorer icon until the real window has become reachable again.
pub(crate) fn finish_restore(handle: isize) -> bool {
    let hwnd = handle as HWND;
    unsafe {
        if !owns_main(hwnd) || !restored(IsWindowVisible(hwnd) != 0, IsIconic(hwnd) != 0) {
            return false;
        }
        tray::remove(hwnd);
        true
    }
}

pub(crate) fn restore_from_tray(hwnd: HWND) -> bool {
    unsafe {
        if !owns_main(hwnd) || !tray::active(hwnd) {
            return false;
        }
        ShowWindow(hwnd, show_command(IsIconic(hwnd) != 0));
        finish_restore(hwnd as isize)
    }
}

// Two integer words only. Never accept a pointer, command line, file or URL.
unsafe extern "system" fn receive(
    hwnd: HWND,
    message: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message as usize == id {
        if let Some(tx) = REQUESTS.get() {
            let _ = tx.try_send(Request::new(Ticket::from_words(wp, lp)));
        }
        return 0;
    }
    if message >= 0xc000 && message == restore_message() {
        if restore_from_tray(hwnd) || IsWindowVisible(hwnd) != 0 {
            SetForegroundWindow(hwnd);
        }
        return 0;
    }
    if let Some(action) = tray::event(hwnd, message, wp, lp) {
        match action {
            tray::Action::Open => {
                if restore_from_tray(hwnd) {
                    SetForegroundWindow(hwnd);
                }
            }
            tray::Action::Exit => {
                // The menu has returned. This callback runs on the window's
                // owner thread, so GPUI consumes the command before we return.
                dispatch_tray_exit(hwnd as isize, || {
                    SendMessageW(hwnd, WM_CLOSE, 0, 0);
                });
            }
            tray::Action::Handled => {}
        }
        return 0;
    }
    if message == WM_NCDESTROY {
        TRAY_EXIT.set(0);
        tray::remove(hwnd);
        RemovePropW(hwnd, PLAY_READY);
        RemovePropW(hwnd, MARK);
        RemoveWindowSubclass(hwnd, Some(receive), id);
    }
    DefSubclassProc(hwnd, message, wp, lp)
}

pub fn mark(window: &gpui::Window, play: Option<Ticket>) -> async_channel::Receiver<Request> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let (tx, rx) = async_channel::bounded(1);
    if let Some(play) = play {
        let _ = tx.try_send(Request::new(play));
    }
    if let Ok(handle) = HasWindowHandle::window_handle(window) {
        if let RawWindowHandle::Win32(win) = handle.as_raw() {
            let hwnd = win.hwnd.get() as HWND;
            unsafe {
                let id = play_message();
                if usize::BITS == 64
                    && id != 0
                    && REQUESTS.set(tx).is_ok()
                    && SetWindowSubclass(hwnd, Some(receive), id as usize, 0) != 0
                {
                    SetPropW(hwnd, PLAY_READY, hwnd);
                }
                SetPropW(hwnd, MARK, hwnd);
            }
        }
    }
    rx
}

fn same_executable(hwnd: HWND) -> bool {
    use std::os::windows::ffi::OsStringExt;
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    unsafe {
        let mut pid = 0;
        if GetWindowThreadProcessId(hwnd, &mut pid) == 0 {
            return false;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut buf = vec![0u16; 32768];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(process);
        ok != 0
            && exe
                .as_os_str()
                .eq_ignore_ascii_case(&std::ffi::OsString::from_wide(&buf[..n as usize]))
    }
}

struct WindowSearch {
    hwnd: HWND,
    has_ticket: bool,
}

// Replacing a running DASH.exe can make QueryFullProcessImageNameW point at its
// renamed backup. A plain launch only activates the session's marked UI. Game
// tickets must still go to the exact executable that owns the shortcut.
fn accepts_launch(has_ticket: bool, handler_ready: bool, same_path: impl FnOnce() -> bool) -> bool {
    (!has_ticket && handler_ready) || same_path()
}

unsafe extern "system" fn find(hwnd: HWND, data: LPARAM) -> i32 {
    let search = &mut *(data as *mut WindowSearch);
    if GetPropW(hwnd, MARK) == hwnd
        && (IsWindowVisible(hwnd) != 0 || tray::active(hwnd))
        && accepts_launch(search.has_ticket, GetPropW(hwnd, PLAY_READY) == hwnd, || {
            same_executable(hwnd)
        })
    {
        search.hwnd = hwnd;
        return 0;
    }
    1
}

#[derive(Default)]
struct TrayRestore(Option<(isize, Duration)>);

impl TrayRestore {
    fn waiting(
        &mut self,
        handle: isize,
        parked: bool,
        elapsed: Duration,
        restore: impl FnOnce(),
    ) -> bool {
        if !parked {
            self.0 = None;
            return false;
        }
        // A window can restore and park again between two polls, keeping its
        // HWND. Retry only the restore request, within the election deadline.
        if self.0.is_none_or(|(last, sent)| {
            last != handle || elapsed.saturating_sub(sent) >= Duration::from_millis(250)
        }) {
            self.0 = Some((handle, elapsed));
            restore();
        }
        true
    }
}

fn forward(
    play: Option<Ticket>,
    restoring: &mut TrayRestore,
    elapsed: Duration,
) -> std::io::Result<bool> {
    let mut search = WindowSearch {
        hwnd: std::ptr::null_mut(),
        has_ticket: play.is_some(),
    };
    unsafe {
        EnumWindows(Some(find), &mut search as *mut WindowSearch as LPARAM);
        let hwnd = search.hwnd;
        if hwnd.is_null() || closing() || GetPropW(hwnd, MARK) != hwnd {
            return Ok(false);
        }
        if restoring.waiting(hwnd as isize, tray::active(hwnd), elapsed, || {
            let message = restore_message();
            if message == 0 || PostMessageW(hwnd, message, 0, 0) == 0 {
                ShowWindowAsync(hwnd, show_command(IsIconic(hwnd) != 0));
            }
        }) {
            // Posting a restore can race the last game releasing its window.
            // Wait for finish_restore to clear the tray property before sending
            // a ticket. If the owner exits instead, elect can safely retry.
            return Ok(false);
        }
        if IsWindowVisible(hwnd) == 0 || GetPropW(hwnd, MARK) != hwnd {
            return Ok(false);
        }
        if let Some(play) = play {
            let id = play_message();
            let (wp, lp) = play.words();
            if usize::BITS != 64
                || id == 0
                || GetPropW(hwnd, PLAY_READY) != hwnd
                || PostMessageW(hwnd, id, wp, lp) == 0
            {
                if closing() || GetPropW(hwnd, MARK) != hwnd {
                    return Ok(false);
                }
                return Err(std::io::ErrorKind::PermissionDenied.into());
            }
        }
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
    Ok(true)
}

pub fn enter(play: Option<Ticket>) -> std::io::Result<Option<OwnedHandle>> {
    let start = Instant::now();
    let mut restoring = TrayRestore::default();
    elect(
        play,
        || claim(INSTANCE),
        closing,
        |ticket| forward(ticket, &mut restoring, start.elapsed()),
        || {
            std::thread::sleep(Duration::from_millis(50));
            start.elapsed()
        },
    )
}

fn elect<T>(
    play: Option<Ticket>,
    mut claim_instance: impl FnMut() -> std::io::Result<Option<T>>,
    mut is_closing: impl FnMut() -> bool,
    mut forward: impl FnMut(Option<Ticket>) -> std::io::Result<bool>,
    mut wait: impl FnMut() -> Duration,
) -> std::io::Result<Option<T>> {
    let mut elapsed = Duration::ZERO;
    let mut deadline = STARTUP;
    let mut saw_shutdown = false;
    loop {
        // A missing HWND can mean startup or exit. Only winning the original
        // mutex permits a fresh UI, even after the closing marker disappears.
        if let Some(guard) = claim_instance()? {
            return Ok(Some(guard));
        }
        if is_closing() {
            if !saw_shutdown {
                // Allow both the window-close grace and the final synchronous
                // Steam shutdown, once. A stuck owner cannot renew this wait.
                deadline = elapsed + SHUTDOWN_GRACE
                    + crate::native::steam_client::SHUTDOWN_TIMEOUT + STARTUP;
                saw_shutdown = true;
            }
        } else {
            if forward(play)? {
                return Ok(None);
            }
            if saw_shutdown {
                // A competing relaunch may already be the new owner.
                deadline = deadline.min(elapsed + STARTUP);
            }
        }
        if elapsed >= deadline {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        elapsed = wait();
    }
}

#[test]
fn tray_exit_is_explicit_scoped_and_consumed_once() {
    assert!(!take_tray_exit(0));
    assert!(!take_tray_exit(41));
    dispatch_tray_exit(41, || {
        assert!(!take_tray_exit(42));
        assert!(take_tray_exit(41));
        assert!(!take_tray_exit(41));
    });
    dispatch_tray_exit(41, || {});
    assert!(!take_tray_exit(41));
}

#[test]
fn tray_restore_requires_a_visible_non_minimized_window() {
    assert_eq!(show_command(true), SW_RESTORE);
    assert_eq!(show_command(false), SW_SHOWNOACTIVATE);
    assert!(!restored(false, false));
    assert!(!restored(true, true));
    assert!(!restored(false, true));
    assert!(restored(true, false));
}

#[test]
fn closing_owner_releases_the_singleton_before_relaunch() {
    let name = format!(r"Local\DASH.Test.Exit.{}", std::process::id());
    let marker = format!("{name}.Closing");
    let mut owner = claim(&name).unwrap();
    let mut signal = claim(&marker).unwrap();
    let guard = elect(
        Some(Ticket::from_words(1, 2)),
        || claim(&name),
        || {
            assert!(claim(&marker).unwrap().is_none());
            drop(signal.take());
            drop(owner.take());
            true
        },
        |_| panic!("never forward to a closing window"),
        || Duration::from_millis(50),
    )
    .unwrap();
    assert!(guard.is_some());
    assert!(claim(&marker).unwrap().is_some());
    assert!(claim(&name).unwrap().is_none());
}

#[test]
fn losing_the_relaunch_race_forwards_the_original_ticket_once() {
    let name = format!(r"Local\DASH.Test.Relay.{}", std::process::id());
    let mut owner = claim(&name).unwrap();
    let play = Some(Ticket::from_words(3, 4));
    let mut shutting_down = true;
    let mut forwarded = 0;
    let guard = elect(
        play,
        || claim(&name),
        || {
            if !shutting_down {
                return false;
            }
            shutting_down = false;
            drop(owner.take());
            owner = claim(&name).unwrap();
            true
        },
        |ticket| {
            assert!(ticket == play);
            forwarded += 1;
            Ok(true)
        },
        || Duration::from_millis(50),
    )
    .unwrap();
    assert!(guard.is_none());
    assert_eq!(forwarded, 1);
}

#[cfg(test)]
mod tray_election_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn relaunch_after_exe_replacement_reaches_the_tray_and_then_the_visible_window() {
        let mut restoring = TrayRestore::default();
        let parked = Cell::new(true);
        let requests = Cell::new(0);
        let elapsed = Cell::new(Duration::ZERO);
        let guard = elect(
            None,
            || Ok(None::<()>),
            || false,
            |play| {
                assert!(accepts_launch(play.is_some(), true, || false));
                Ok(!restoring.waiting(42, parked.get(), elapsed.get(), || {
                    requests.set(requests.get() + 1);
                    parked.set(false);
                }))
            },
            || {
                elapsed.set(elapsed.get() + Duration::from_millis(50));
                elapsed.get()
            },
        )
        .unwrap();
        assert!(guard.is_none());
        assert_eq!(requests.get(), 1);
        assert!(!parked.get());
    }

    #[test]
    fn renamed_or_unrelated_exe_never_receives_game_tickets() {
        for ready in [true, false] {
            assert!(!accepts_launch(true, ready, || false));
            assert!(accepts_launch(true, ready, || true));
        }
        assert!(!accepts_launch(false, false, || false));
        assert!(accepts_launch(false, false, || true));
    }

    #[test]
    fn marker_is_specific_to_the_executable_path() {
        let name = |path: &str| marker_name(std::ffi::OsStr::new(path));
        let current = name(r"C:\Games\DASH.exe");
        assert_eq!(current, name(r"c:\games\dash.EXE"));
        assert_ne!(current, name(r"C:\Old\DASH.exe"));
        assert_ne!(current, name(r"C:\Games\Other.exe"));
    }

    #[test]
    fn open_window_receives_its_ticket_without_waiting() {
        let play = Some(Ticket::from_words(1, 2));
        let result = elect(
            play,
            || Ok(None::<()>),
            || false,
            |ticket| {
                assert!(ticket == play);
                Ok(true)
            },
            || panic!("an open window should not wait"),
        );
        assert!(result.unwrap().is_none());
    }

    #[test]
    fn same_window_reparked_between_polls_retries_restore_but_delivers_once() {
        let clock = Cell::new(Duration::ZERO);
        let mut restoring = TrayRestore::default();
        let mut requests = Vec::new();
        let mut delivered = 0;
        let play = Some(Ticket::from_words(17, 18));
        let result = elect(
            play,
            || Ok(None::<()>),
            || false,
            |ticket| {
                let now = clock.get();
                // The first restore was immediately followed by another park.
                // Only the second request leaves the window open at the poll.
                let parked = requests.len() < 2;
                if restoring.waiting(42, parked, now, || requests.push(now)) {
                    return Ok(false);
                }
                assert!(ticket == play);
                delivered += 1;
                Ok(true)
            },
            || {
                clock.set(clock.get() + Duration::from_millis(50));
                clock.get()
            },
        );
        assert!(result.unwrap().is_none());
        assert_eq!(requests, [Duration::ZERO, Duration::from_millis(250)]);
        assert_eq!(delivered, 1);
    }

    #[test]
    fn replacement_window_or_acknowledged_restore_resets_retry_delay() {
        let mut restoring = TrayRestore::default();
        let mut requests = 0;
        let mut send = || requests += 1;
        assert!(restoring.waiting(42, true, Duration::ZERO, &mut send));
        assert!(restoring.waiting(43, true, Duration::from_millis(50), &mut send));
        assert!(!restoring.waiting(43, false, Duration::from_millis(100), &mut send));
        assert!(restoring.waiting(43, true, Duration::from_millis(150), &mut send));
        assert_eq!(requests, 3);
    }

    #[test]
    fn closing_during_restore_waits_for_both_cleanup_phases_and_wins_once() {
        let elapsed = Cell::new(Duration::ZERO);
        let cleanup = SHUTDOWN_GRACE + crate::native::steam_client::SHUTDOWN_TIMEOUT;
        let mut restore = 0;
        let guard = elect(
            None,
            || Ok((elapsed.get() > cleanup).then_some(42)),
            || elapsed.get() > Duration::ZERO,
            |_| {
                restore += 1;
                Ok(false)
            },
            || {
                elapsed.set(elapsed.get() + Duration::from_secs(1));
                elapsed.get()
            },
        )
        .unwrap();
        assert_eq!(guard, Some(42));
        assert_eq!(restore, 1);
    }

    #[test]
    fn losing_the_race_waits_for_the_successor_and_sends_only_one_ticket() {
        let step = Cell::new(0);
        let play = Some(Ticket::from_words(11, 12));
        let mut delivered = 0;
        let result = elect(
            play,
            || Ok(None::<()>),
            || step.get() == 1,
            |ticket| {
                assert!(ticket == play);
                if step.get() < 3 {
                    return Ok(false);
                }
                delivered += 1;
                Ok(true)
            },
            || {
                step.set(step.get() + 1);
                Duration::from_secs(step.get())
            },
        );
        assert!(result.unwrap().is_none());
        assert_eq!(delivered, 1);
    }

    #[test]
    fn unresponsive_or_stale_owners_never_report_success_or_renew_the_wait() {
        let limit = STARTUP + SHUTDOWN_GRACE + crate::native::steam_client::SHUTDOWN_TIMEOUT;
        for (marker_until, expected) in [
            (Duration::ZERO, STARTUP),
            (Duration::from_secs(1), STARTUP + Duration::from_secs(1)),
            (Duration::MAX, limit),
        ] {
            let elapsed = Cell::new(Duration::ZERO);
            let result = elect(
                None,
                || Ok(None::<()>),
                || elapsed.get() < marker_until,
                |_| Ok(false),
                || {
                    assert!(elapsed.get() < limit);
                    elapsed.set(elapsed.get() + Duration::from_secs(1));
                    elapsed.get()
                },
            );
            assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
            assert_eq!(elapsed.get(), expected);
        }
    }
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
