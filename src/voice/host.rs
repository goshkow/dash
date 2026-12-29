//! One call, one private WebView2 on a worker STA. No browser UI or host objects.
mod content;

use async_channel::{Receiver, Sender};
use std::{
    cell::Cell,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr::{null, null_mut},
    rc::Rc,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use webview2_com::{self as web, Microsoft::Web::WebView2::Win32::*};
use windows_core::{w, Interface, Result as WinResult, BOOL, HSTRING, PWSTR};
use windows_sys::Win32::{
    Foundation::{HWND, WAIT_FAILED},
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    },
    UI::WindowsAndMessaging::*,
};
use wv_windows::Win32::{Foundation, System::Com::*};

const PAGE: &str = "https://voice.dash.invalid/index.html";
#[cfg(not(test))]
const MEDIA: &str = include_str!("media.html");
// The isolated WebView2 test uses a synthetic audio source, no ICE servers
// and relay-only transport. Exercise the real relay parser, then remove all
// destinations before giving the resulting SDP to the browser's JSEP engine.
#[cfg(test)]
static MEDIA: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    include_str!("media.html").replace(
        "c.offered = true;",
        r#"
        if (!real) {
            const config = pc.getConfiguration();
            if (config.iceTransportPolicy !== 'relay' || config.iceServers.length) throw Error();
            c.peer = '456';
            const setRemote = pc.setRemoteDescription.bind(pc);
            pc.setRemoteDescription = ({type, sdp}) => {
                const offline = sdp.replace(/^a=(?:candidate:.*|end-of-candidates)\r\n/gm, '');
                if (/candidate:/i.test(offline)) throw Error();
                return setRemote({type, sdp: offline});
            };
        }
        c.offered = true;"#,
    )
});
const LIMIT: usize = 160 * 1024;
const QUEUE: usize = 24;
const ERROR: &str = "Не удалось запустить голосовую связь.";
const BOOT: Duration = Duration::from_secs(30);
// The page expires the microphone after 12s. Allow its final error to arrive
// before the independent native deadline closes the event channel.
const LEASE: Duration = Duration::from_secs(18);

pub(super) struct Host {
    commands: Sender<String>,
    events: Receiver<String>,
    #[cfg(test)]
    shutdown: Receiver<bool>,
    #[cfg(test)]
    pause: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Host {
    pub(super) fn send(&self, text: String) -> bool {
        valid(&text) && self.commands.try_send(text).is_ok()
    }

    pub(super) async fn recv(&mut self) -> Option<String> {
        self.events.recv().await.ok()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // Never block GPUI on COM or on the browser releasing file locks.
        self.commands.close();
        self.events.close();
    }
}

pub(super) fn start(microphone: bool) -> Result<Host, &'static str> {
    let (to_web, commands) = async_channel::bounded(QUEUE);
    let (events, from_web) = async_channel::bounded(QUEUE);
    #[cfg(test)]
    let (finished, shutdown) = async_channel::bounded(1);
    #[cfg(test)]
    let pause = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let host = Host {
        commands: to_web,
        events: from_web,
        #[cfg(test)]
        shutdown,
        #[cfg(test)]
        pause: pause.clone(),
    };
    // Either side can stall independently. If native dispatch stalls the page
    // stops its tracks on lease expiry. If JS stalls the STA closes the view.
    let (pulse, watch) = mpsc::sync_channel(1);
    let stop_commands = host.commands.clone();
    let stop_events = host.events.clone();
    thread::Builder::new()
        .name("dash-voice-watch".into())
        .spawn(move || {
            let mut timeout = BOOT;
            while watch.recv_timeout(timeout).is_ok() {
                timeout = LEASE;
            }
            stop_commands.close();
            stop_events.close();
        })
        .map_err(|_| ERROR)?;
    thread::Builder::new()
        .name("dash-voice-media".into())
        .spawn(move || {
            let session = Rc::new(Session {
                commands,
                events,
                pulse,
                microphone,
                armed: Cell::new(false),
                phase: Cell::new(Phase::Blank),
                ready: Cell::new(false),
                #[cfg(test)]
                pause,
            });
            let _cleaned = launch(&session);
            #[cfg(test)]
            let _ = finished.try_send(_cleaned);
        })
        .map_err(|_| ERROR)?;
    Ok(host)
}

fn valid(text: &str) -> bool {
    !text.is_empty() && text.len() <= LIMIT && !text.contains('\0')
}

fn failed() -> windows_core::Error {
    windows_core::Error::from_hresult(Foundation::E_FAIL)
}

fn string(get: impl FnOnce(*mut PWSTR) -> WinResult<()>) -> WinResult<String> {
    let mut value = PWSTR::null();
    get(&mut value)?;
    Ok(web::take_pwstr(value))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Blank,
    Navigating,
    Served,
    Loaded,
}

struct Session {
    commands: Receiver<String>,
    events: Sender<String>,
    pulse: mpsc::SyncSender<()>,
    microphone: bool,
    armed: Cell<bool>,
    phase: Cell<Phase>,
    ready: Cell<bool>,
    #[cfg(test)]
    pause: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Session {
    fn stop(&self) {
        self.armed.set(false);
        self.commands.close();
        self.events.close();
    }

    fn active(&self) -> bool {
        !self.commands.is_closed() && !self.events.is_closed()
    }

    fn live(&self) -> bool {
        self.active() && self.phase.get() == Phase::Loaded && self.ready.get()
    }

    fn receive(&self, text: String) -> WinResult<()> {
        if !self.active() || !valid(&text) {
            return Err(failed());
        }
        let data: serde_json::Value = serde_json::from_str(&text).map_err(|_| failed())?;
        match data["type"].as_str() {
            Some("ready") if !self.ready.replace(true) => {}
            Some("alive") if self.live() => return self.pulse.try_send(()).map_err(|_| failed()),
            Some("ready" | "alive") | None => return Err(failed()),
            Some("stopped" | "error") => self.armed.set(false),
            _ if !self.live() => return Err(failed()),
            _ => {}
        }
        self.events.try_send(text).map_err(|_| failed())
    }

    fn command(&self, text: &str) -> WinResult<()> {
        let data: serde_json::Value = serde_json::from_str(text).map_err(|_| failed())?;
        match data["type"].as_str() {
            Some("start") if data["microphone"].as_bool() == Some(self.microphone) => {
                self.armed.set(self.microphone);
            }
            Some("stop") => self.armed.set(false),
            // Never even ask the page to request a device in an isolated host.
            Some("start" | "lease") | None => return Err(failed()),
            _ => {}
        }
        Ok(())
    }

    fn complete<T: 'static>(
        &self,
        start: impl FnOnce(Box<dyn FnOnce(WinResult<()>, Option<T>) -> WinResult<()>>) -> WinResult<()>,
    ) -> WinResult<T> {
        let result = Rc::new(Cell::new(None));
        let slot = result.clone();
        start(Box::new(move |status, value| {
            slot.set(Some(status.ok().and(value)));
            Ok(())
        }))?;
        while self.active() {
            if let Some(value) = result.take() {
                return value.ok_or_else(failed);
            }
            pump()?;
        }
        Err(failed())
    }

    unsafe fn serve(&self, view: &ICoreWebView2) -> WinResult<()> {
        view.Navigate(&HSTRING::from(PAGE))?;
        let mut next = Instant::now();
        while self.active() {
            if self.live() {
                #[cfg(test)]
                if self.pause.load(std::sync::atomic::Ordering::Acquire) {
                    next = Instant::now() + LEASE;
                }
                if Instant::now() >= next {
                    if string(|p| view.Source(p))? != PAGE {
                        return Err(failed());
                    }
                    view.PostWebMessageAsString(w!("{\"type\":\"lease\"}"))?;
                    next = Instant::now() + Duration::from_secs(2);
                }
                // Drain at most one command before letting COM deliver events.
                if let Ok(text) = self.commands.try_recv() {
                    if string(|p| view.Source(p))? != PAGE {
                        return Err(failed());
                    }
                    self.command(&text)?;
                    view.PostWebMessageAsString(&HSTRING::from(text.as_str()))?;
                }
            }
            pump()?;
        }
        Ok(())
    }
}

fn pump() -> WinResult<()> {
    let mut msg = MSG::default();
    unsafe {
        if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_QUIT {
                return Err(failed());
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        } else if MsgWaitForMultipleObjectsEx(0, null(), 40, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            == WAIT_FAILED
        {
            return Err(failed());
        }
    }
    Ok(())
}

struct Window {
    hwnd: HWND,
    controller: Option<ICoreWebView2Controller>,
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            if let Some(controller) = self.controller.take() {
                let _ = controller.Close();
            }
            if GetWindowThreadProcessId(self.hwnd, null_mut())
                == windows_sys::Win32::System::Threading::GetCurrentThreadId()
            {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

impl Window {
    // Capture a wait-only handle while the controller still owns this process.
    // Looking the PID up after Close could race PID reuse.
    fn browser_process(&self) -> Option<OwnedHandle> {
        unsafe {
            let view = self.controller.as_ref()?.CoreWebView2().ok()?;
            let mut pid = 0;
            view.BrowserProcessId(&mut pid).ok()?;
            if pid == 0 {
                return None;
            }
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if handle.is_null() {
                return None;
            }
            Some(OwnedHandle::from_raw_handle(handle))
        }
    }

    unsafe fn open() -> WinResult<Self> {
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            windows_sys::w!("STATIC"),
            null(),
            WS_POPUP | WS_DISABLED | WS_CLIPCHILDREN,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if hwnd.is_null() {
            return Err(failed());
        }
        Ok(Self {
            hwnd,
            controller: None,
        })
    }

    unsafe fn run(&mut self, session: &Rc<Session>, path: &Path) -> WinResult<()> {
        let folder = HSTRING::from(path.as_os_str());
        let settings = web::CoreWebView2EnvironmentOptions::default();
        settings.set_exclusive_user_data_folder_access(true);
        settings.set_allow_single_sign_on_using_os_primary_account(false);
        settings.set_are_browser_extensions_enabled(false);
        let settings: ICoreWebView2EnvironmentOptions = settings.into();
        let env: ICoreWebView2Environment = session.complete(|callback| {
            let done = web::CreateCoreWebView2EnvironmentCompletedHandler::create(callback);
            #[cfg(target_env = "gnu")]
            return crate::accounts::epic::loader::create_with_options(&folder, &settings, &done);
            #[cfg(not(target_env = "gnu"))]
            CreateCoreWebView2EnvironmentWithOptions(
                windows_core::PCWSTR::null(),
                &folder,
                &settings,
                &done,
            )
        })?;
        let env = env.cast::<ICoreWebView2Environment10>()?;
        // Policy or an environment variable can override the requested folder.
        let actual = string(|p| env.UserDataFolder(p))?;
        if Path::new(&actual).canonicalize().map_err(|_| failed())?
            != path.canonicalize().map_err(|_| failed())?
        {
            return Err(failed());
        }
        let options = env.CreateCoreWebView2ControllerOptions()?;
        options.SetIsInPrivateModeEnabled(true)?;
        let controller: ICoreWebView2Controller = session.complete(|callback| {
            env.CreateCoreWebView2ControllerWithOptions(
                Foundation::HWND(self.hwnd),
                &options,
                &web::CreateCoreWebView2ControllerCompletedHandler::create(callback),
            )
        })?;
        self.controller = Some(controller.clone());
        controller.SetIsVisible(false)?;
        controller
            .cast::<ICoreWebView2Controller4>()?
            .SetAllowExternalDrop(false)?;
        let view = controller.CoreWebView2()?.cast::<ICoreWebView2_27>()?;
        let mut private = BOOL::default();
        view.Profile()?.IsInPrivateModeEnabled(&mut private)?;
        if !private.as_bool() || !session.active() {
            return Err(failed());
        }
        content::configure(&view, &env, session)?;
        session.serve(&view)
    }
}

fn launch(session: &Rc<Session>) -> bool {
    let Ok(profile) = tempfile::Builder::new().prefix("dash-voice-").tempdir() else {
        session.stop();
        return false;
    };
    let mut browser = None;
    unsafe {
        if session.active() && CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() {
            if let Ok(mut window) = Window::open() {
                let _ = window.run(session, profile.path());
                session.stop();
                browser = window.browser_process();
            }
            CoUninitialize();
        }
    }
    session.stop();
    // Close is asynchronous. Let the browser finish its final writes before
    // removing the private directory, otherwise it may even recreate files
    // after a successful deletion. This runs only on the media worker.
    if let Some(process) = browser {
        unsafe {
            WaitForSingleObject(process.as_raw_handle(), 15_000);
        }
    }
    // A child process may retain a file lock a little longer, or the wait
    // handle may be unavailable. Retry only our own temporary directory.
    for delay in [0, 50, 100, 200, 400, 800, 1200, 1600, 2000, 2500] {
        thread::sleep(Duration::from_millis(delay));
        match std::fs::remove_dir_all(profile.path()) {
            Ok(()) => {
                let _ = profile.keep();
                return true;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => {}
        }
    }
    profile.close().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;

    #[test]
    fn limits_transport_messages() {
        assert!(valid(&"x".repeat(LIMIT)));
        assert!(!valid(&"я".repeat(LIMIT / 2 + 1)));
        assert!(!valid("message\0tail"));
        assert!(!valid(""));
    }

    async fn next(host: &mut Host) -> serde_json::Value {
        let text = timeout(BOOT, host.recv())
            .await
            .expect("media timeout")
            .expect("media channel closed");
        serde_json::from_str(&text).expect("invalid media event")
    }

    fn smoke(pause: bool) {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let mut host = start(false).unwrap();
                assert!(next(&mut host).await["type"] == "ready");
                assert!(host.send(r#"{"type":"start","microphone":false}"#.into()));
                let offer = next(&mut host).await;
                assert!(offer["type"] == "offer");
                let sdp = offer["sdp"].as_str().expect("missing offer");
                assert!(sdp.starts_with("v=0\r\n") && sdp.contains("\r\nm=audio "));
                assert!(sdp.contains(" opus/48000") && !sdp.contains("m=video "));
                assert!(!sdp.contains("a=candidate:"));
                if pause {
                    host.pause.store(true, std::sync::atomic::Ordering::Release);
                    let event = next(&mut host).await;
                    assert!(event["type"] == "error" && event["reason"] == "connection");
                } else {
                    let relay = include_str!("host/relay.sdp")
                        .lines()
                        .collect::<Vec<_>>()
                        .join("\r\n")
                        + "\r\n";
                    let answer = serde_json::json!({"type": "answer", "sdp": relay});
                    assert!(host.send(answer.to_string()));
                    let event = next(&mut host).await;
                    assert_eq!(event["type"], "applied", "relay answer: {event}");
                    let update = serde_json::json!({
                        "type": "description", "version": 1,
                        "sdp": relay + "a=ssrc:10 msid:Self-1-10\r\na=ssrc:30 msid:Peer-1-456-30 track\r\n"
                    });
                    assert!(host.send(update.to_string()));
                    let event = next(&mut host).await;
                    assert_eq!(event["type"], "ack", "relay update: {event}");
                    assert_eq!(event["version"], 1);
                    assert!(host.send(r#"{"type":"stop"}"#.into()));
                    assert!(next(&mut host).await["type"] == "stopped");
                }
                let shutdown = host.shutdown.clone();
                drop(host);
                assert!(timeout(Duration::from_secs(30), shutdown.recv())
                    .await
                    .unwrap()
                    .unwrap());
            });
    }

    #[test]
    #[ignore = "isolated WebView2, synthetic audio only"]
    fn local_voice_media() {
        smoke(false);
    }

    #[test]
    #[ignore = "isolated WebView2, simulate silent native host"]
    fn local_voice_media_lease_expiry() {
        smoke(true);
    }
}
