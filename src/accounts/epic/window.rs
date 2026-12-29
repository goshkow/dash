//! A private, single-use Epic sign-in WebView on a worker STA.
//! No injected scripts or host objects.
use std::{
    cell::Cell,
    ptr::{null, null_mut},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::{Duration, Instant},
};
use webview2_com::{self as web, Microsoft::Web::WebView2::Win32::*};
use windows_core::{w, Interface, Result as WinResult, BOOL, HSTRING, PWSTR};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, WAIT_FAILED},
    Graphics::Gdi::{
        ClientToScreen, CreateRoundRectRgn, DeleteObject, GetStockObject, SetWindowRgn, BLACK_BRUSH,
    },
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{
        HiDpi::{GetDpiForWindow, GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext},
        Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_ESCAPE, VK_SHIFT},
        WindowsAndMessaging::*,
    },
};
use wv_windows::Win32::{Foundation, System::Com::*};

const REDIRECT: &str = "https://www.epicgames.com/id/api/redirect?clientId=34a02cf8f4414e29b15921876da36f9a&responseType=code";
const LIMIT: usize = 8192;
const FALLBACK: &str = "Не удалось войти. Нажмите «Открыть в браузере».";

fn allowed(uri: &str) -> bool {
    uri.starts_with("https://www.epicgames.com/id/")
        && (!uri.starts_with("https://www.epicgames.com/id/api/redirect") || uri == REDIRECT)
}

fn frame_allowed(uri: &str) -> bool {
    // The Epic page embeds challenges. Frames cannot initiate the code exchange.
    if matches!(uri, "about:blank" | "about:srcdoc") {
        return true;
    }
    let Ok(url) = url::Url::parse(uri) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && (matches!(host, "www.google.com" | "challenges.cloudflare.com")
            || [
                "epicgames.com",
                "hcaptcha.com",
                "recaptcha.net",
                "arkoselabs.com",
            ]
            .iter()
            .any(|domain| {
                host == *domain || host.strip_suffix(*domain).is_some_and(|s| s.ends_with('.'))
            }))
}

fn is_json(status: i32, media_type: &str) -> bool {
    status == 200
        && media_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json")
}

fn decode(bytes: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Redirect<'a> {
        #[serde(rename = "authorizationCode")]
        code: &'a str,
    }
    if bytes.len() > LIMIT || !bytes.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    let data: Redirect = serde_json::from_slice(bytes).ok()?;
    super::auth_code(data.code).filter(|s| s == data.code)
}

fn read_code(stream: IStream) -> Result<String, Stop> {
    let mut buffer = zeroize::Zeroizing::new([0u8; LIMIT + 1]);
    let mut used = 0;
    while used < buffer.len() {
        let mut count = 0;
        let rest = &mut buffer[used..];
        unsafe {
            stream
                .Read(
                    rest.as_mut_ptr().cast(),
                    rest.len() as u32,
                    Some(&mut count),
                )
                .ok()?;
        }
        if count == 0 {
            break;
        }
        used += count as usize;
    }
    decode(&buffer[..used]).ok_or(Stop::Failed)
}

fn string(get: impl FnOnce(*mut PWSTR) -> WinResult<()>) -> WinResult<String> {
    let mut value = PWSTR::null();
    get(&mut value)?;
    Ok(web::take_pwstr(value))
}

#[derive(Clone, Copy, Debug)]
enum Stop {
    Cancelled,
    Failed,
    #[cfg(test)]
    BlankLoaded,
}

impl From<windows_core::Error> for Stop {
    fn from(_: windows_core::Error) -> Self {
        Self::Failed
    }
}

#[derive(Clone, Copy)]
enum Page {
    Login,
    #[cfg(test)]
    Blank {
        stop_on_load: bool,
    },
    #[cfg(test)]
    Local(&'static str),
}

impl Page {
    fn url(self) -> &'static str {
        match self {
            Self::Login => super::LOGIN,
            #[cfg(test)]
            Self::Blank { .. } => "about:blank",
            #[cfg(test)]
            Self::Local(url) => url,
        }
    }

    fn redirect(self) -> &'static str {
        #[cfg(test)]
        if let Self::Local(url) = self {
            return url;
        }
        REDIRECT
    }

    fn allows(self, uri: &str) -> bool {
        match self {
            Self::Login => allowed(uri),
            #[cfg(test)]
            Self::Blank { .. } | Self::Local(_) => uri == self.url(),
        }
    }
}

#[derive(Default)]
struct Visit {
    stop: Cell<Option<Stop>>,
    id: Cell<u64>,
    redirect: Cell<bool>,
    loaded: Cell<Option<Instant>>,
    response: Cell<Option<ICoreWebView2WebResourceResponseView>>,
}

impl Visit {
    fn start(&self, id: u64, uri: &str, page: Page) {
        self.id.set(id);
        self.redirect.set(uri == page.redirect());
        self.loaded.set(None);
        self.response.set(None);
    }

    fn ready(&self) -> Option<(u64, ICoreWebView2WebResourceResponseView)> {
        let loaded = self.loaded.get()?;
        if loaded.elapsed() > Duration::from_secs(5) {
            self.stop.set(Some(Stop::Failed));
            return None;
        }
        self.response
            .take()
            .map(|response| (self.id.get(), response))
    }
}

// All handlers and the controller live on this thread. Close releases the
// registrations. No handler retains a controller or its webview.
unsafe fn configure(
    view: &ICoreWebView2_18,
    visit: &Rc<Visit>,
    page: Page,
    controller: &Rc<ICoreWebView2Controller>,
) -> WinResult<()> {
    let settings = view.Settings()?.cast::<ICoreWebView2Settings4>()?;
    settings.SetIsPasswordAutosaveEnabled(false)?;
    settings.SetIsGeneralAutofillEnabled(false)?;
    settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
    settings.SetAreDefaultContextMenusEnabled(false)?;
    settings.SetAreDefaultScriptDialogsEnabled(false)?;
    settings.SetAreDevToolsEnabled(false)?;
    settings.SetAreHostObjectsAllowed(false)?;
    settings.SetIsWebMessageEnabled(false)?;
    settings.SetIsBuiltInErrorPageEnabled(false)?;

    // Leave text editing, Tab traversal and all other keys to WebView2.
    let state = visit.clone();
    controller.add_AcceleratorKeyPressed(
        &web::AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut key = 0;
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                args.VirtualKey(&mut key)?;
                args.KeyEventKind(&mut kind)?;
                if key == u32::from(VK_ESCAPE)
                    && kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    && GetKeyState(VK_CONTROL as i32) >= 0
                    && GetKeyState(VK_SHIFT as i32) >= 0
                {
                    args.SetHandled(true)?;
                    state.stop.set(Some(Stop::Cancelled));
                }
            }
            Ok(())
        })),
        &mut 0,
    )?;

    macro_rules! on {
        ($method:ident, $handler:ident, $callback:expr) => {
            view.$method(&web::$handler::create(Box::new($callback)), &mut 0)?;
        };
    }
    on!(
        add_PermissionRequested,
        PermissionRequestedEventHandler,
        |_, args| {
            if let Some(args) = args {
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
            }
            Ok(())
        }
    );
    on!(
        add_DownloadStarting,
        DownloadStartingEventHandler,
        |_, args| {
            if let Some(args) = args {
                args.SetCancel(true)?;
                args.SetHandled(true)?;
            }
            Ok(())
        }
    );
    on!(
        add_LaunchingExternalUriScheme,
        LaunchingExternalUriSchemeEventHandler,
        |_, args| {
            if let Some(args) = args {
                args.SetCancel(true)?;
            }
            Ok(())
        }
    );
    on!(
        add_BasicAuthenticationRequested,
        BasicAuthenticationRequestedEventHandler,
        |_, args| {
            if let Some(args) = args {
                args.SetCancel(true)?;
            }
            Ok(())
        }
    );
    on!(
        add_ClientCertificateRequested,
        ClientCertificateRequestedEventHandler,
        |_, args| {
            if let Some(args) = args {
                args.SetCancel(true)?;
                args.SetHandled(true)?;
            }
            Ok(())
        }
    );
    on!(
        add_ServerCertificateErrorDetected,
        ServerCertificateErrorDetectedEventHandler,
        |_, args| {
            if let Some(args) = args {
                args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL)?;
            }
            Ok(())
        }
    );
    let state = visit.clone();
    on!(
        add_NewWindowRequested,
        NewWindowRequestedEventHandler,
        move |_, args| {
            state.stop.set(Some(Stop::Failed));
            if let Some(args) = args {
                args.SetHandled(true)?;
            }
            Ok(())
        }
    );
    let state = visit.clone();
    on!(
        add_WindowCloseRequested,
        WindowCloseRequestedEventHandler,
        move |_, _| {
            state.stop.set(Some(Stop::Cancelled));
            Ok(())
        }
    );
    let state = visit.clone();
    on!(add_ProcessFailed, ProcessFailedEventHandler, move |_, _| {
        state.stop.set(Some(Stop::Failed));
        Ok(())
    });
    on!(
        add_FrameNavigationStarting,
        NavigationStartingEventHandler,
        move |_, args| {
            if let Some(args) = args {
                if !string(|p| args.Uri(p)).is_ok_and(|uri| frame_allowed(&uri)) {
                    args.SetCancel(true)?;
                }
            }
            Ok(())
        }
    );
    let surface = Rc::downgrade(controller);
    let state = visit.clone();
    on!(
        add_NavigationStarting,
        NavigationStartingEventHandler,
        move |_, args| {
            if let Some(args) = args {
                let mut id = 0;
                let uri = string(|p| args.Uri(p)).unwrap_or_default();
                if page.allows(&uri) && args.NavigationId(&mut id).is_ok() {
                    // Hide only the final JSON document, before its first paint.
                    // If Epic redirects back to a challenge it must be visible.
                    let redirect = uri == page.redirect();
                    if redirect != state.redirect.get()
                        && surface
                            .upgrade()
                            .is_none_or(|c| c.SetIsVisible(!redirect).is_err())
                    {
                        state.stop.set(Some(Stop::Failed));
                        args.SetCancel(true)?;
                        return Ok(());
                    }
                    state.start(id, &uri, page);
                } else {
                    state.stop.set(Some(Stop::Failed));
                    args.SetCancel(true)?;
                }
            }
            Ok(())
        }
    );
    let state = visit.clone();
    on!(
        add_NavigationCompleted,
        NavigationCompletedEventHandler,
        move |sender, args| {
            if let (Some(view), Some(args)) = (sender, args) {
                let mut id = 0;
                args.NavigationId(&mut id)?;
                if id != state.id.get() {
                    return Ok(());
                }
                let mut success = BOOL::default();
                args.IsSuccess(&mut success)?;
                if !success.as_bool() {
                    state.stop.set(Some(Stop::Failed));
                } else if state.redirect.get() {
                    let mut status = 0;
                    args.cast::<ICoreWebView2NavigationCompletedEventArgs2>()?
                        .HttpStatusCode(&mut status)?;
                    if status == 200 && string(|p| view.Source(p))? == page.redirect() {
                        state.loaded.set(Some(Instant::now()));
                    } else {
                        state.stop.set(Some(Stop::Failed));
                    }
                }
                #[cfg(test)]
                if matches!(page, Page::Blank { stop_on_load: true })
                    && success.as_bool()
                    && string(|p| view.Source(p))? == "about:blank"
                {
                    state.stop.set(Some(Stop::BlankLoaded));
                }
            }
            Ok(())
        }
    );
    let state = visit.clone();
    on!(
        add_WebResourceResponseReceived,
        WebResourceResponseReceivedEventHandler,
        move |_, args| {
            if !state.redirect.get() {
                return Ok(());
            }
            let Some(args) = args else { return Ok(()) };
            let request = args.Request()?;
            if string(|p| request.Uri(p))? != page.redirect()
                || string(|p| request.Method(p))? != "GET"
            {
                return Ok(());
            }
            let headers = request.Headers()?;
            if string(|p| headers.GetHeader(w!("Sec-Fetch-Dest"), p))? != "document"
                || string(|p| headers.GetHeader(w!("Sec-Fetch-Mode"), p))? != "navigate"
            {
                return Ok(());
            }
            let response = args.Response()?;
            let mut status = 0;
            response.StatusCode(&mut status)?;
            let content_type = string(|p| response.Headers()?.GetHeader(w!("Content-Type"), p))?;
            if is_json(status, &content_type) {
                state.response.set(Some(response));
            } else {
                state.stop.set(Some(Stop::Failed));
            }
            Ok(())
        }
    );
    Ok(())
}

// Logical pixels in the DASH client area, including its custom title bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Pane {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    radius: i32,
}

impl Pane {
    fn new(width: i32, height: i32, dpi: u32) -> Self {
        let scale = |px: i32| (px * dpi as i32 + 48) / 96;
        let left = scale(24);
        let top = scale(92);
        Self {
            left,
            top,
            width: (width - 2 * left).max(0),
            height: (height - top - left).max(0),
            radius: scale(16),
        }
    }

    unsafe fn apply(self, hwnd: HWND, controller: &ICoreWebView2Controller) -> Result<(), Stop> {
        let visible = self.width > 0 && self.height > 0;
        if visible {
            let diameter = self.radius * 2;
            let region = CreateRoundRectRgn(0, 0, self.width, self.height, diameter, diameter);
            if region.is_null() {
                return Err(Stop::Failed);
            }
            // A successful SetWindowRgn transfers ownership to Windows.
            if SetWindowRgn(hwnd, region, 1) == 0 {
                DeleteObject(region);
                return Err(Stop::Failed);
            }
            controller.SetBounds(Foundation::RECT {
                left: 0,
                top: 0,
                right: self.width,
                bottom: self.height,
            })?;
        }
        let show = if visible {
            SWP_SHOWWINDOW
        } else {
            SWP_HIDEWINDOW
        };
        if SetWindowPos(
            hwnd,
            null_mut(),
            self.left,
            self.top,
            self.width,
            self.height,
            SWP_NOACTIVATE | SWP_NOZORDER | show,
        ) == 0
        {
            return Err(Stop::Failed);
        }
        Ok(())
    }
}

struct Host {
    parent: HWND,
    hwnd: HWND,
    cancel: Arc<AtomicBool>,
    visit: Rc<Visit>,
    controller: Option<ICoreWebView2Controller>,
    pane: Option<Pane>,
    origin: Option<(i32, i32)>,
    focused: bool,
}

impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            if let Some(controller) = self.controller.take() {
                let _ = controller.Close();
            }
            if GetWindowThreadProcessId(self.hwnd, null_mut()) == GetCurrentThreadId() {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

impl Host {
    unsafe fn open(cancel: Arc<AtomicBool>, parent: HWND) -> Result<Self, Stop> {
        static EPIC: OnceLock<u16> = OnceLock::new();
        let instance = GetModuleHandleW(null());
        let class = *EPIC.get_or_init(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: instance,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: GetStockObject(BLACK_BRUSH),
                lpszClassName: windows_sys::w!("DASH.EpicSignIn"),
                ..Default::default()
            })
        });
        if class == 0 {
            return Err(Stop::Failed);
        }
        // Only this STA owns the child and its WebView. Never subclass the
        // GPUI window or block its thread waiting for this message pump.
        let hwnd = CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            class as *const u16,
            windows_sys::w!("Epic Games"),
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | WS_TABSTOP,
            0,
            0,
            0,
            0,
            parent,
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err(Stop::Failed);
        }
        Ok(Self {
            parent,
            hwnd,
            cancel,
            visit: Rc::default(),
            controller: None,
            pane: None,
            origin: None,
            focused: false,
        })
    }

    fn check(&mut self) -> Result<(), Stop> {
        unsafe {
            if self.cancel.load(Ordering::Acquire)
                || GetParent(self.hwnd) != self.parent
                || IsWindow(self.parent) == 0
            {
                return Err(Stop::Cancelled);
            }
            if let Some(stop) = self.visit.stop.get() {
                return Err(stop);
            }
            let Some(controller) = &self.controller else {
                return Ok(());
            };
            let mut client = RECT::default();
            let dpi = GetDpiForWindow(self.parent);
            if dpi == 0 || GetClientRect(self.parent, &mut client) == 0 {
                return Err(Stop::Failed);
            }
            let pane = Pane::new(client.right, client.bottom, dpi);
            if self.pane != Some(pane) {
                pane.apply(self.hwnd, controller)?;
                self.pane = Some(pane);
            }
            let mut origin = POINT::default();
            if ClientToScreen(self.hwnd, &mut origin) == 0 {
                return Err(Stop::Failed);
            }
            if self.origin != Some((origin.x, origin.y)) {
                controller.NotifyParentWindowPositionChanged()?;
                self.origin = Some((origin.x, origin.y));
            }

            // Do not activate DASH if another app was selected during startup.
            if self.visit.redirect.get()
                || IsWindowVisible(self.hwnd) == 0
                || IsIconic(self.parent) != 0
                || GetForegroundWindow() != self.parent
            {
                self.focused = false;
            } else if !self.focused {
                self.focused = controller
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
                    .is_ok();
            }
        }
        Ok(())
    }

    // Keep cancellation responsive during both WebView startup and sign-in.
    fn wait<T>(&mut self, seconds: u64, mut done: impl FnMut() -> Option<T>) -> Result<T, Stop> {
        let start = Instant::now();
        loop {
            self.check()?;
            if let Some(result) = done() {
                return Ok(result);
            }
            if start.elapsed() >= Duration::from_secs(seconds) {
                return Err(Stop::Failed);
            }
            pump()?;
        }
    }

    fn complete<T: 'static>(
        &mut self,
        start: impl FnOnce(Box<dyn FnOnce(WinResult<()>, Option<T>) -> WinResult<()>>) -> WinResult<()>,
    ) -> Result<T, Stop> {
        let result = Rc::new(Cell::new(None));
        let slot = result.clone();
        start(Box::new(move |status, value| {
            slot.set(Some(status.ok().and(value)));
            Ok(())
        }))?;
        self.wait(30, || result.take())?.ok_or(Stop::Failed)
    }

    unsafe fn browser(
        &mut self,
        folder: &HSTRING,
        page: Page,
    ) -> Result<(ICoreWebView2_18, Rc<ICoreWebView2Controller>), Stop> {
        let env: ICoreWebView2Environment = self.complete(|callback| {
            let done = web::CreateCoreWebView2EnvironmentCompletedHandler::create(callback);
            #[cfg(target_env = "gnu")]
            return super::loader::create(folder, &done);
            #[cfg(not(target_env = "gnu"))]
            CreateCoreWebView2EnvironmentWithOptions(
                windows_core::PCWSTR::null(),
                folder,
                None,
                &done,
            )
        })?;
        let env = env.cast::<ICoreWebView2Environment10>()?;
        let options = env.CreateCoreWebView2ControllerOptions()?;
        options.SetIsInPrivateModeEnabled(true)?;
        let hwnd = Foundation::HWND(self.hwnd);
        let controller: ICoreWebView2Controller = self.complete(|callback| {
            env.CreateCoreWebView2ControllerWithOptions(
                hwnd,
                &options,
                &web::CreateCoreWebView2ControllerCompletedHandler::create(callback),
            )
        })?;
        self.controller = Some(controller.clone());
        controller
            .cast::<ICoreWebView2Controller4>()?
            .SetAllowExternalDrop(false)?;
        let view = controller.CoreWebView2()?.cast::<ICoreWebView2_18>()?;
        let controller = Rc::new(controller);
        configure(&view, &self.visit, page, &controller)?;
        Ok((view, controller))
    }

    unsafe fn sign_in(
        &mut self,
        view: &ICoreWebView2_18,
        controller: &ICoreWebView2Controller,
        page: Page,
    ) -> Result<String, Stop> {
        let visit = self.visit.clone();
        controller.SetIsVisible(true)?;
        self.check()?;
        view.Navigate(&HSTRING::from(page.url()))?;

        // NavigationCompleted and WebResourceResponseReceived can arrive in
        // either order. Do not fetch any response body before both agree.
        let timeout = match page {
            Page::Login => 900,
            #[cfg(test)]
            Page::Blank { .. } | Page::Local(_) => 15,
        };
        let (id, response) = self.wait(timeout, || visit.ready())?;
        #[cfg(test)]
        if matches!(page, Page::Local(_)) {
            let mut visible = BOOL::default();
            controller.IsVisible(&mut visible)?;
            assert!(!visible.as_bool(), "the code must never be shown");
        }
        if string(|p| view.Source(p))? != page.redirect() {
            return Err(Stop::Failed);
        }
        let stream = self.complete(|callback| {
            response.GetContent(
                &web::WebResourceResponseViewGetContentCompletedHandler::create(callback),
            )
        })?;
        if visit.id.get() != id
            || !visit.redirect.get()
            || string(|p| view.Source(p))? != page.redirect()
        {
            return Err(Stop::Failed);
        }
        let code = read_code(stream)?;
        self.check()?;
        Ok(code)
    }
}

// The parent belongs to another thread. Follow moves, DPI changes and resizes
// even while WebView2 is idle, without a hook on the GPUI message loop.
fn pump() -> Result<(), Stop> {
    let mut msg = MSG::default();
    unsafe {
        if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_QUIT {
                return Err(Stop::Cancelled);
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        } else if MsgWaitForMultipleObjectsEx(0, null(), 16, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            == WAIT_FAILED
        {
            return Err(Stop::Failed);
        }
    }
    Ok(())
}

fn launch(cancel: Arc<AtomicBool>, parent: HWND, page: Page) -> Result<String, Stop> {
    if cancel.load(Ordering::Acquire) {
        return Err(Stop::Cancelled);
    }
    let mut pid = 0;
    unsafe {
        if GetWindowThreadProcessId(parent, &mut pid) == 0
            || pid != std::process::id()
            || GetAncestor(parent, GA_ROOT) != parent
        {
            return Err(Stop::Failed);
        }
    }
    let profile = tempfile::Builder::new()
        .prefix("dash-epic-")
        .tempdir()
        .map_err(|_| Stop::Failed)?;
    let folder = HSTRING::from(profile.path().as_os_str());
    let result = unsafe {
        let previous = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(parent));
        if previous.is_null() {
            return Err(Stop::Failed);
        }
        let result = CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(Stop::from)
            .and_then(|_| {
                let result = Host::open(cancel, parent).and_then(|mut host| {
                    let (view, controller) = host.browser(&folder, page)?;
                    host.sign_in(&view, &controller, page)
                });
                CoUninitialize();
                result
            });
        SetThreadDpiAwarenessContext(previous);
        result
    };
    // The browser process may briefly hold locks after controller.Close().
    for _ in 0..15 {
        if std::fs::remove_dir_all(profile.path()).is_ok() {
            let _ = profile.keep();
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    result
}

pub(super) fn run(cancel: Arc<AtomicBool>, parent: isize) -> Result<Option<String>, &'static str> {
    match launch(cancel.clone(), parent as HWND, Page::Login) {
        _ if cancel.load(Ordering::Acquire) => Ok(None),
        Ok(code) => Ok(Some(code)),
        Err(Stop::Cancelled) => Ok(None),
        Err(Stop::Failed) => Err(FALLBACK),
        #[cfg(test)]
        Err(Stop::BlankLoaded) => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_requested_epic_redirect_is_accepted() {
        let url = url::Url::parse(super::super::LOGIN).unwrap();
        assert!(allowed(url.as_str()));
        assert_eq!(
            url.query_pairs()
                .find(|(k, _)| k == "redirectUrl")
                .unwrap()
                .1,
            REDIRECT
        );
        assert!(allowed(REDIRECT));
        for uri in [
            REDIRECT.replace("https:", "http:"),
            REDIRECT.replace(".com/", ".com.example/"),
            REDIRECT.replace(".com/", ".com@example.org/"),
            REDIRECT.replace(".com/", ".com:8443/"),
            REDIRECT.replace("clientId=34", "clientId=ff"),
            REDIRECT.replace("responseType=code", "responseType=token"),
            format!("{REDIRECT}&responseType=code"),
            format!("{REDIRECT}#fragment"),
        ] {
            assert!(!allowed(&uri));
        }
        assert!(frame_allowed("https://newassets.hcaptcha.com/test"));
        assert!(!frame_allowed("https://fakehcaptcha.com/test"));
        assert!(!frame_allowed("file:///example"));
    }

    #[test]
    fn only_small_json_objects_with_a_single_valid_code_are_accepted() {
        assert!(is_json(200, "Application/JSON; charset=utf-8"));
        assert!(!is_json(302, "application/json"));
        assert!(!is_json(200, "text/html"));
        let code = "0123456789abcdef0123456789abcdef";
        let json = format!(r#"{{"authorizationCode":"{code}","other":null}}"#);
        assert_eq!(decode(json.as_bytes()).as_deref(), Some(code));
        for invalid in [
            code.to_string(),
            format!(r#"["{code}"]"#),
            format!(r#"{{"access_token":"{code}"}}"#),
            format!(r#"{{"authorizationCode":"{code}","authorizationCode":"{code}"}}"#),
            json.replace(code, "short"),
            format!("{json}{}", " ".repeat(LIMIT)),
        ] {
            assert!(decode(invalid.as_bytes()).is_none());
        }
    }

    #[test]
    fn changing_pages_invalidates_the_previous_redirect() {
        let state = Visit::default();
        state.start(1, REDIRECT, Page::Login);
        state.loaded.set(Some(Instant::now()));
        assert!(state.ready().is_none());
        state.start(2, super::super::LOGIN, Page::Login);
        assert!(!state.redirect.get());
        assert!(state.loaded.get().is_none());
        assert!(state.ready().is_none());
    }

    #[test]
    fn cancellation_before_startup_never_creates_a_window() {
        assert_eq!(run(Arc::new(AtomicBool::new(true)), 0), Ok(None));
        assert_eq!(run(Arc::default(), 0), Err(FALLBACK));
    }

    #[test]
    fn pane_tracks_client_dpi_and_small_windows() {
        assert_eq!(
            Pane::new(1500, 900, 144),
            Pane {
                left: 36,
                top: 138,
                width: 1428,
                height: 726,
                radius: 24,
            }
        );
        let small = Pane::new(48, 108, 96);
        assert_eq!((small.width, small.height), (0, 0));
    }

    struct HiddenParent(HWND);

    impl HiddenParent {
        fn new() -> Self {
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    windows_sys::w!("STATIC"),
                    null(),
                    WS_POPUP | WS_CLIPCHILDREN,
                    0,
                    0,
                    960,
                    640,
                    null_mut(),
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                )
            };
            assert!(!hwnd.is_null());
            Self(hwnd)
        }
    }

    impl Drop for HiddenParent {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(
                start.elapsed() < Duration::from_secs(40),
                "child window timed out"
            );
            pump().unwrap();
        }
    }

    #[test]
    #[ignore = "offline cross-thread WebView2 resize and cancellation on about:blank"]
    fn epic_window_inline() {
        use windows_sys::Win32::Graphics::Gdi::{
            CreateRectRgn, GetWindowRgn, PtInRegion, ScreenToClient,
        };
        let parent = HiddenParent::new();
        let handle = parent.0 as isize;
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        let worker = std::thread::spawn(move || {
            launch(
                token,
                handle as HWND,
                Page::Blank {
                    stop_on_load: false,
                },
            )
        });
        unsafe {
            wait_until(|| {
                let child = GetWindow(parent.0, GW_CHILD);
                worker.is_finished()
                    || (!child.is_null()
                        && GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE != 0)
            });
            let child = GetWindow(parent.0, GW_CHILD);
            assert!(!child.is_null(), "no embedded WebView2 host");
            assert_ne!(
                GetWindowThreadProcessId(child, null_mut()),
                GetCurrentThreadId()
            );
            assert_eq!(GetAncestor(child, GA_ROOT), parent.0);
            assert_eq!(
                GetWindowLongW(child, GWL_STYLE) as u32 & (WS_CHILD | WS_POPUP),
                WS_CHILD
            );
            assert_eq!(IsWindowVisible(child), 0);

            for (width, height) in [(960, 640), (1170, 792), (812, 510)] {
                assert_ne!(
                    SetWindowPos(
                        parent.0,
                        null_mut(),
                        10,
                        10,
                        width,
                        height,
                        SWP_NOACTIVATE | SWP_NOZORDER
                    ),
                    0
                );
                let pane = Pane::new(width, height, GetDpiForWindow(parent.0));
                wait_until(|| {
                    let mut bounds = RECT::default();
                    assert_ne!(GetWindowRect(child, &mut bounds), 0);
                    let mut pos = POINT {
                        x: bounds.left,
                        y: bounds.top,
                    };
                    assert_ne!(ScreenToClient(parent.0, &mut pos), 0);
                    (
                        pos.x,
                        pos.y,
                        bounds.right - bounds.left,
                        bounds.bottom - bounds.top,
                    ) == (pane.left, pane.top, pane.width, pane.height)
                });
                let region = CreateRectRgn(0, 0, 0, 0);
                assert_ne!(GetWindowRgn(child, region), 0);
                assert_eq!(PtInRegion(region, 0, 0), 0);
                assert_ne!(PtInRegion(region, pane.width / 2, pane.height / 2), 0);
                DeleteObject(region);
            }
            cancel.store(true, Ordering::Release);
            wait_until(|| worker.is_finished());
            assert!(matches!(worker.join().unwrap(), Err(Stop::Cancelled)));
            assert!(GetWindow(parent.0, GW_CHILD).is_null());
            assert_eq!(IsWindow(child), 0);
        }
    }

    #[test]
    #[ignore = "offline WebView2 JSON handoff using only a local test endpoint"]
    fn epic_window_json() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let endpoint = TcpListener::bind("127.0.0.1:0").unwrap();
        let uri = Box::leak(
            format!("http://{}/callback", endpoint.local_addr().unwrap()).into_boxed_str(),
        );
        let server = std::thread::spawn(move || {
            let (mut client, _) = endpoint.accept().unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(8)))
                .unwrap();
            let mut request = [0; 4096];
            let _ = client.read(&mut request).unwrap();
            let response = r#"{"authorizationCode":"00000000000000000000000000000000"}"#;
            write!(client,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).unwrap();
        });
        let parent = HiddenParent::new();
        let value =
            launch(Arc::default(), parent.0, Page::Local(uri)).expect("local JSON response");
        server.join().unwrap();
        assert!(value == "0".repeat(32));
    }

    #[test]
    #[ignore = "initializes a test WebView2 on about:blank only"]
    fn epic_window_smoke() {
        let parent = HiddenParent::new();
        assert!(matches!(
            launch(Arc::default(), parent.0, Page::Blank { stop_on_load: true }),
            Err(Stop::BlankLoaded)
        ));
    }
}
