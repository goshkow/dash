//! All network-facing page requests are replaced on the STA. The WebRTC
//! transport itself is separate from WebResourceRequested.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use windows_sys::Win32::UI::Shell::SHCreateMemStream;

fn permission_uri(uri: &str) -> bool {
    // PermissionRequested reports an origin, WebMessageReceived a full URI.
    matches!(
        uri,
        "https://voice.dash.invalid" | "https://voice.dash.invalid/" | PAGE
    )
}

fn document_headers(microphone: bool) -> WinResult<HSTRING> {
    let (_, body) = MEDIA.split_once("<script>").ok_or_else(failed)?;
    let (js, _) = body.split_once("</script>").ok_or_else(failed)?;
    // HTML parsing normalizes source line endings before the CSP digest.
    let hash = STANDARD.encode(Sha256::digest(js.replace("\r\n", "\n").as_bytes()));
    let mic = if microphone { "(self)" } else { "()" };
    Ok(HSTRING::from(format!(
        "Content-Type: text/html; charset=utf-8\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\n\
         Permissions-Policy: microphone={mic}, camera=(), display-capture=(), geolocation=()\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'sha256-{hash}'; \
         media-src blob:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
    )))
}

unsafe fn local_response(
    env: &ICoreWebView2Environment,
    microphone: bool,
) -> WinResult<ICoreWebView2WebResourceResponse> {
    let raw = SHCreateMemStream(MEDIA.as_ptr(), MEDIA.len() as u32);
    if raw.is_null() {
        return Err(failed());
    }
    // SHCreateMemStream returns one owned COM reference, transferred here.
    let stream = IStream::from_raw(raw);
    env.CreateWebResourceResponse(&stream, 200, w!("OK"), &document_headers(microphone)?)
}

unsafe fn main_document(args: &ICoreWebView2WebResourceRequestedEventArgs) -> WinResult<bool> {
    let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
    args.ResourceContext(&mut context)?;
    let mut source = COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS::default();
    args.cast::<ICoreWebView2WebResourceRequestedEventArgs2>()?
        .RequestedSourceKind(&mut source)?;
    let request = args.Request()?;
    Ok(context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
        && source == COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_DOCUMENT
        && string(|p| request.Uri(p))? == PAGE
        && string(|p| request.Method(p))? == "GET")
}

pub(super) unsafe fn configure(
    view: &ICoreWebView2_27,
    env: &ICoreWebView2Environment,
    session: &Rc<Session>,
) -> WinResult<()> {
    let settings = view.Settings()?.cast::<ICoreWebView2Settings6>()?;
    settings.SetIsPasswordAutosaveEnabled(false)?;
    settings.SetIsGeneralAutofillEnabled(false)?;
    settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
    settings.SetAreDefaultContextMenusEnabled(false)?;
    settings.SetAreDefaultScriptDialogsEnabled(false)?;
    settings.SetAreDevToolsEnabled(false)?;
    settings.SetAreHostObjectsAllowed(false)?;
    settings.SetIsBuiltInErrorPageEnabled(false)?;
    settings.SetIsStatusBarEnabled(false)?;
    settings.SetIsZoomControlEnabled(false)?;
    settings.SetIsPinchZoomEnabled(false)?;
    settings.SetIsSwipeNavigationEnabled(false)?;
    settings.SetIsWebMessageEnabled(true)?;
    settings.SetIsScriptEnabled(true)?;

    // No handler retains a webview or controller. Shut down if any argument
    // cannot be inspected or if a security decision cannot be applied.
    macro_rules! on {
        ($method:ident, $handler:ident, |$ctx:pat_param, $sender:pat_param, $arg:pat_param| $body:block) => {{
            let state = session.clone();
            view.$method(&web::$handler::create(Box::new(move |sender, args| {
                let result = (|| -> WinResult<()> {
                    let $ctx = &state;
                    let $sender = sender.ok_or_else(failed)?;
                    let $arg = args.ok_or_else(failed)?;
                    $body
                    Ok(())
                })();
                if result.is_err() {
                    state.stop();
                }
                result
            })), &mut 0)?;
        }};
    }
    let document = local_response(env, session.microphone)?;
    let blocked =
        env.CreateWebResourceResponse(None, 403, w!("Forbidden"), w!("Cache-Control: no-store"))?;
    view.AddWebResourceRequestedFilterWithRequestSourceKinds(
        w!("*"),
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
    )?;
    on!(
        add_WebResourceRequested,
        WebResourceRequestedEventHandler,
        |s, _, args| {
            // Install the denial first so even a failed lookup has a response.
            args.SetResponse(&blocked)?;
            if s.active() && s.phase.get() == Phase::Navigating && main_document(&args)? {
                args.SetResponse(&document)?;
                s.phase.set(Phase::Served);
            }
        }
    );
    on!(
        add_NavigationStarting,
        NavigationStartingEventHandler,
        |s, _, args| {
            args.SetCancel(true)?;
            if !s.active() || s.phase.get() != Phase::Blank || string(|p| args.Uri(p))? != PAGE {
                return Err(failed());
            }
            s.phase.set(Phase::Navigating);
            args.SetCancel(false)?;
        }
    );
    on!(
        add_FrameNavigationStarting,
        NavigationStartingEventHandler,
        |_, _, args| {
            args.SetCancel(true)?;
        }
    );
    on!(
        add_SourceChanged,
        SourceChangedEventHandler,
        |_, view, _| {
            if string(|p| view.Source(p))? != PAGE {
                return Err(failed());
            }
        }
    );
    on!(
        add_NavigationCompleted,
        NavigationCompletedEventHandler,
        |s, view, args| {
            let mut ok = BOOL::default();
            let mut status = 0;
            args.IsSuccess(&mut ok)?;
            args.cast::<ICoreWebView2NavigationCompletedEventArgs2>()?
                .HttpStatusCode(&mut status)?;
            if s.phase.get() != Phase::Served
                || !ok.as_bool()
                || status != 200
                || string(|p| view.Source(p))? != PAGE
            {
                return Err(failed());
            }
            s.phase.set(Phase::Loaded);
        }
    );
    on!(
        add_WebMessageReceived,
        WebMessageReceivedEventHandler,
        |s, view, args| {
            if !matches!(s.phase.get(), Phase::Served | Phase::Loaded)
                || string(|p| args.Source(p))? != PAGE
                || string(|p| view.Source(p))? != PAGE
            {
                return Err(failed());
            }
            s.receive(string(|p| args.TryGetWebMessageAsString(p))?)?;
        }
    );
    on!(
        add_PermissionRequested,
        PermissionRequestedEventHandler,
        |s, view, args| {
            args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
            let args = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()?;
            args.SetSavesInProfile(false)?;
            args.SetHandled(true)?;
            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
            args.PermissionKind(&mut kind)?;
            // The user gesture is in GPUI. Only the subsequent explicit start
            // command can arm a host created for a real call.
            if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
                && s.microphone
                && s.armed.get()
                && permission_uri(&string(|p| args.Uri(p))?)
                && string(|p| view.Source(p))? == PAGE
                && s.live()
            {
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
            }
        }
    );
    on!(
        add_NewWindowRequested,
        NewWindowRequestedEventHandler,
        |_, _, args| {
            args.SetHandled(true)?;
        }
    );
    on!(
        add_LaunchingExternalUriScheme,
        LaunchingExternalUriSchemeEventHandler,
        |_, _, args| {
            args.SetCancel(true)?;
        }
    );
    on!(
        add_DownloadStarting,
        DownloadStartingEventHandler,
        |_, _, args| {
            args.SetCancel(true)?;
            args.SetHandled(true)?;
        }
    );
    on!(
        add_SaveAsUIShowing,
        SaveAsUIShowingEventHandler,
        |_, _, args| {
            args.SetCancel(true)?;
        }
    );
    on!(
        add_ScreenCaptureStarting,
        ScreenCaptureStartingEventHandler,
        |_, _, args| {
            args.SetCancel(true)?;
            args.SetHandled(true)?;
        }
    );
    on!(
        add_NotificationReceived,
        NotificationReceivedEventHandler,
        |_, _, args| {
            args.SetHandled(true)?;
        }
    );
    on!(
        add_BasicAuthenticationRequested,
        BasicAuthenticationRequestedEventHandler,
        |_, _, args| {
            args.SetCancel(true)?;
        }
    );
    on!(
        add_ClientCertificateRequested,
        ClientCertificateRequestedEventHandler,
        |_, _, args| {
            args.SetCancel(true)?;
            args.SetHandled(true)?;
        }
    );
    on!(
        add_ServerCertificateErrorDetected,
        ServerCertificateErrorDetectedEventHandler,
        |_, _, args| {
            args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL)?;
        }
    );
    on!(
        add_WindowCloseRequested,
        WindowCloseRequestedEventHandler,
        |s, _, _| {
            s.stop();
        }
    );
    on!(add_ProcessFailed, ProcessFailedEventHandler, |s, _, _| {
        s.stop();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_only_accepts_the_exact_local_origin() {
        for uri in [
            PAGE,
            "https://voice.dash.invalid",
            "https://voice.dash.invalid/",
        ] {
            assert!(permission_uri(uri));
        }
        for uri in [
            "http://voice.dash.invalid/",
            "https://voice.dash.invalid.evil.example/index.html",
            "https://voice.dash.invalid@evil.example/",
            "https://voice.dash.invalid:8443/",
            "https://voice.dash.invalid/other",
            "https://voice.dash.invalid/index.html?redirect=1",
            "about:blank",
            "",
        ] {
            assert!(!permission_uri(uri));
        }
    }

    #[test]
    fn isolated_page_blocks_mic_and_permits_only_embedded_script() {
        let headers = document_headers(false).unwrap().to_string_lossy();
        assert!(headers.contains("microphone=(), camera=(), display-capture=()"));
        assert!(headers.contains("default-src 'none'; script-src 'sha256-"));
        assert!(!headers.contains("unsafe-inline"));
        assert_eq!(MEDIA.matches("<script>").count(), 1);
    }
}
