//! Windows Core Audio for DASH's private Steam installation only.
use std::{path::Path, sync::mpsc, thread::JoinHandle, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Image {
    Steam,
    WebHelper,
}

fn image_kind(image_path: &str, root: &Path) -> Option<Image> {
    let path = image_path.replace('/', "\\").to_lowercase();
    let dir = root.to_string_lossy().replace('/', "\\").to_lowercase();
    let dir = dir.trim_end_matches('\\');
    if dir.is_empty() {
        return None;
    }
    let relative = path.strip_prefix(dir)?.strip_prefix('\\')?;
    if relative == "steam.exe" {
        return Some(Image::Steam);
    }
    // A name match under steamapps (including a game's own CEF) is insufficient.
    let helper = relative.strip_prefix(r"bin\cef\")?;
    let mut parts = helper.split('\\');
    if parts.next_back()? == "steamwebhelper.exe"
        && parts.all(|part| !matches!(part, "" | "." | ".."))
    {
        Some(Image::WebHelper)
    } else {
        None
    }
}

// Arm Core Audio notifications before spawning the private client.
fn launch_worker(
    task: impl FnOnce(mpsc::SyncSender<()>) + Send + 'static,
) -> Option<JoinHandle<()>> {
    let (ready, armed) = mpsc::sync_channel(0);
    let thread = std::thread::Builder::new()
        .name("dash-steam-audio".into())
        .spawn(move || task(ready))
        .ok()?;
    // Slow or disabled audio services must not stall a game launch. On
    // timeout the worker can still catch up with the live client.
    if let Err(mpsc::RecvTimeoutError::Disconnected) =
        armed.recv_timeout(Duration::from_millis(250))
    {
        return None;
    }
    Some(thread)
}

// Keep the original handle only when our write may have changed the volume.
// Pending writes can be retried. A later manual unmute is final for this ID.
enum Mute<T> {
    Pending,
    AlreadyMuted,
    Applied(T, bool),
    Released,
}

impl<T> Mute<T> {
    fn refresh(
        &mut self,
        open: impl FnOnce() -> Option<T>,
        read: impl Fn(&T) -> Option<bool>,
        mute: impl FnOnce(&T) -> bool,
    ) {
        match self {
            Self::Applied(volume, confirmed) => match read(volume) {
                Some(false) => *self = Self::Released,
                Some(true) => *confirmed = true,
                None => {}
            },
            Self::Pending => {
                let Some(volume) = open() else { return };
                match read(&volume) {
                    Some(true) => *self = Self::AlreadyMuted,
                    Some(false) => {
                        if mute(&volume) {
                            // A failed readback leaves us responsible for restoration.
                            // A write with no effect can be retried on the next scan.
                            match read(&volume) {
                                None => *self = Self::Applied(volume, false),
                                Some(true) => *self = Self::Applied(volume, true),
                                Some(false) => {}
                            }
                        }
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }
}

#[cfg(any(test, feature = "previews"))]
mod imp {
    use std::path::Path;

    pub(crate) fn start_muting(_: &Path) {}
    pub(crate) fn stop_muting(_: bool) {}
}

#[cfg(not(any(test, feature = "previews")))]
mod imp {
    use super::{image_kind, launch_worker, Mute};
    use crate::native::{steam_client::process_image_path, steam_runtime::is_managed_root};
    use std::{
        collections::HashMap,
        path::Path,
        sync::{mpsc, Mutex},
        thread::JoinHandle,
        time::{Duration, Instant},
    };
    use windows_core::{implement, AgileReference, Interface, Ref, PCWSTR};
    use wv_windows::Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{
            eRender, EDataFlow, ERole, IAudioSessionControl, IAudioSessionControl2,
            IAudioSessionManager2, IAudioSessionNotification, IAudioSessionNotification_Impl,
            IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
            ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE, DEVICE_STATE_ACTIVE,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        },
    };

    fn owns_session(root: &Path, pid: u32) -> bool {
        process_image_path(pid).is_some_and(|path| image_kind(&path, root).is_some())
    }

    struct Com;
    impl Com {
        fn enter() -> Option<Self> {
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()? };
            Some(Self)
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    fn managers() -> windows_core::Result<(u32, Vec<IAudioSessionManager2>)> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let mut managers = Vec::new();
            let count = devices.GetCount()?;
            for index in 0..count {
                if let Ok(manager) = devices
                    .Item(index)
                    .and_then(|d| d.Activate(CLSCTX_ALL, None))
                {
                    managers.push(manager);
                }
            }
            Ok((count, managers))
        }
    }

    fn for_sessions(
        manager: &IAudioSessionManager2,
        mut visit: impl FnMut(&IAudioSessionControl),
    ) -> bool {
        unsafe {
            let Ok(list) = manager.GetSessionEnumerator() else {
                return false;
            };
            let Ok(count) = list.GetCount() else {
                return false;
            };
            for i in 0..count {
                if let Ok(session) = list.GetSession(i) {
                    visit(&session);
                }
            }
            true
        }
    }

    fn single_pid(control: &IAudioSessionControl2) -> Option<u32> {
        // The generated GetProcessId wrapper treats AUDCLNT_S_NO_SINGLE_PROCESS
        // as success. Require exactly S_OK, and S_FALSE for system sounds.
        let mut pid = 0;
        unsafe {
            let vtbl = control.vtable();
            let raw = control.as_raw();
            ((vtbl.GetProcessId)(raw, &mut pid).0 == 0
                && pid != 0
                && (vtbl.IsSystemSoundsSession)(raw).0 == 1)
                .then_some(pid)
        }
    }

    fn instance(control: &IAudioSessionControl2) -> Option<String> {
        unsafe {
            let id = control.GetSessionInstanceIdentifier().ok()?;
            if id.is_null() {
                return None;
            }
            let name = id.to_string().ok();
            CoTaskMemFree(Some(id.0.cast()));
            name.filter(|s| !s.is_empty())
        }
    }

    struct Saved {
        pid: u32,
        control: IAudioSessionControl2,
        volume: ISimpleAudioVolume,
    }

    #[derive(Default)]
    struct Sessions(HashMap<String, Mute<Saved>>);

    impl Sessions {
        fn prune_expired(&mut self) {
            self.0.retain(|_, state| {
                let Mute::Applied(saved, _) = state else {
                    return true;
                };
                unsafe {
                    saved
                        .control
                        .GetState()
                        .map(|s| s.0 != 2) // AudioSessionStateExpired = 2
                        .unwrap_or(false)
                }
            });
        }

        fn mute(&mut self, root: &Path, session: &IAudioSessionControl) {
            self.prune_expired();
            let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                return;
            };
            let Some(pid) = single_pid(&control) else {
                return;
            };
            let Some(id) = instance(&control) else {
                return;
            };
            if matches!(self.0.get(&id), None | Some(Mute::Pending)) && !owns_session(root, pid) {
                return;
            }
            self.0.entry(id).or_insert(Mute::Pending).refresh(
                || {
                    Some(Saved {
                        pid,
                        control,
                        volume: session.cast().ok()?,
                    })
                },
                |s| unsafe { s.volume.GetMute().ok().map(|v| v.as_bool()) },
                |s| unsafe { s.volume.SetMute(true, std::ptr::null()).is_ok() },
            );
        }
    }

    impl Drop for Sessions {
        fn drop(&mut self) {
            // Restore only the original session, even if its process has already exited.
            for (id, saved) in &self.0 {
                let Mute::Applied(saved, _) = saved else {
                    continue;
                };
                if single_pid(&saved.control) == Some(saved.pid)
                    && instance(&saved.control).as_ref() == Some(id)
                {
                    unsafe {
                        let _ = saved.volume.SetMute(false, std::ptr::null());
                    }
                }
            }
        }
    }

    enum Event {
        Created(Option<AgileReference<IAudioSessionControl>>),
        DevicesChanged,
        Stop(bool),
    }

    #[implement(IAudioSessionNotification, IMMNotificationClient)]
    struct Notification {
        tx: mpsc::Sender<Event>,
    }

    impl Notification {
        fn devices_changed(&self) -> windows_core::Result<()> {
            let _ = self.tx.send(Event::DevicesChanged);
            Ok(())
        }
    }

    // COM callbacks only wake the worker. Never change registrations here.
    impl IMMNotificationClient_Impl for Notification_Impl {
        fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows_core::Result<()> {
            self.devices_changed()
        }
        fn OnDeviceAdded(&self, _: &PCWSTR) -> windows_core::Result<()> {
            self.devices_changed()
        }
        fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows_core::Result<()> {
            self.devices_changed()
        }
        fn OnDefaultDeviceChanged(
            &self,
            flow: EDataFlow,
            _: ERole,
            _: &PCWSTR,
        ) -> windows_core::Result<()> {
            if flow == eRender {
                self.devices_changed()?;
            }
            Ok(())
        }
        fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows_core::Result<()> {
            Ok(())
        }
    }

    impl IAudioSessionNotification_Impl for Notification_Impl {
        fn OnSessionCreated(
            &self,
            session: Ref<'_, IAudioSessionControl>,
        ) -> windows_core::Result<()> {
            let reference = session.as_ref().and_then(|s| AgileReference::new(s).ok());
            let _ = self.tx.send(Event::Created(reference));
            Ok(())
        }
    }

    struct Endpoints {
        notification: IAudioSessionNotification,
        // The enumerator doesn't retain a COM reference to its callback.
        devices: Option<(IMMDeviceEnumerator, IMMNotificationClient)>,
        count: Option<u32>,
        subscribed: u32,
        managers: Vec<(IAudioSessionManager2, bool)>,
    }

    impl Endpoints {
        fn subscribe(&self) -> windows_core::Result<(IMMDeviceEnumerator, IMMNotificationClient)> {
            let listener: IMMNotificationClient = self.notification.cast()?;
            unsafe {
                let enumerator: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                enumerator.RegisterEndpointNotificationCallback(&listener)?;
                Ok((enumerator, listener))
            }
        }

        fn clear(&mut self) {
            for (manager, registered) in self.managers.drain(..) {
                if registered {
                    let _ = unsafe { manager.UnregisterSessionNotification(&self.notification) };
                }
            }
            self.subscribed = 0;
        }

        fn refresh(&mut self, mut visit: impl FnMut(&IAudioSessionControl)) {
            if self.devices.is_none() {
                self.devices = self.subscribe().ok();
            }
            let Ok((count, managers)) = managers() else {
                self.count = None; // Keep existing listeners during a transient outage.
                return;
            };
            self.clear();
            self.count = Some(count);
            for manager in managers {
                let ok = unsafe {
                    manager
                        .RegisterSessionNotification(&self.notification)
                        .is_ok()
                };
                // GetCount arms callbacks even when there are no active sessions.
                if for_sessions(&manager, &mut visit) && ok {
                    self.subscribed += 1;
                }
                self.managers.push((manager, ok));
            }
        }

        fn retry(&self) -> Option<Instant> {
            (self.devices.is_none() || self.count != Some(self.subscribed))
                .then(|| Instant::now() + Duration::from_secs(5))
        }
    }

    impl Drop for Endpoints {
        fn drop(&mut self) {
            if let Some((enumerator, listener)) = self.devices.take() {
                let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&listener) };
            }
            self.clear();
        }
    }

    fn run(
        ready: mpsc::SyncSender<()>,
        root: &Path,
        tx: mpsc::Sender<Event>,
        rx: mpsc::Receiver<Event>,
    ) {
        let Some(_com) = Com::enter() else { return };
        let mut sessions = Sessions::default();
        let mut endpoints = Endpoints {
            notification: Notification { tx }.into(),
            devices: None,
            count: None,
            subscribed: 0,
            managers: Vec::new(),
        };
        // GetCount arms the listeners. The first watch pass scans all sessions.
        endpoints.refresh(|_| {});
        let _ = ready.send(());
        watch(root, &mut endpoints, &mut sessions, rx);
    }

    fn watch(
        root: &Path,
        endpoints: &mut Endpoints,
        sessions: &mut Sessions,
        rx: mpsc::Receiver<Event>,
    ) {
        let mut scan = Instant::now();
        let mut earliest = scan;
        let mut refresh = endpoints.retry();
        loop {
            let now = Instant::now();
            let changed = refresh.is_some_and(|deadline| now >= deadline);
            if changed || now >= scan {
                if changed {
                    // Coalesce bursts from one plug/unplug without delaying the first event.
                    endpoints.refresh(|s| sessions.mute(root, s));
                    earliest = Instant::now() + Duration::from_millis(150);
                    refresh = endpoints.retry();
                } else {
                    for (manager, _) in &endpoints.managers {
                        for_sessions(manager, |s| sessions.mute(root, s));
                    }
                }
                let partial = endpoints.count != Some(endpoints.subscribed);
                scan = Instant::now() + Duration::from_millis(if partial { 125 } else { 500 });
            }
            let deadline = refresh.map_or(scan, |t| t.min(scan));
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Event::DevicesChanged) => {
                    refresh = Some(earliest);
                    continue;
                }
                Ok(Event::Stop(restore)) => {
                    if !restore {
                        sessions.0.clear();
                    }
                    break;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Event::Created(Some(reference))) => {
                    if let Ok(session) = reference.resolve() {
                        sessions.mute(root, &session);
                        continue;
                    }
                }
                _ => {}
            }
            // Resolve can fail even after the callback marshalled a control.
            scan = Instant::now();
        }
    }

    struct Worker {
        tx: mpsc::Sender<Event>,
        thread: JoinHandle<()>,
    }

    impl Worker {
        fn prepare(root: &Path) -> Option<Self> {
            let root = root.to_owned();
            let (tx, rx) = mpsc::channel();
            let sender = tx.clone();
            let thread = launch_worker(move |ready| run(ready, &root, sender, rx))?;
            Some(Self { tx, thread })
        }

        fn stop(self, restore: bool) {
            let _ = self.tx.send(Event::Stop(restore));
            // Bound wait so a stalled Audiosrv cannot hang DASH exit forever.
            let (done_tx, done_rx) = mpsc::channel();
            let handle = self.thread;
            let _ = std::thread::Builder::new()
                .name("dash-audio-stop".into())
                .spawn(move || {
                    let _ = handle.join();
                    let _ = done_tx.send(());
                });
            let _ = done_rx.recv_timeout(Duration::from_millis(1200));
        }
    }

    static MANAGED: Mutex<Option<Worker>> = Mutex::new(None);

    pub(crate) fn start_muting(root: &Path) {
        if is_managed_root(root) {
            if let Ok(mut guard) = MANAGED.lock() {
                if let Some(previous) = guard.take() {
                    previous.stop(true);
                }
                *guard = Worker::prepare(root);
            }
        }
    }

    pub(crate) fn stop_muting(restore: bool) {
        if let Ok(mut guard) = MANAGED.lock() {
            if let Some(worker) = guard.take() {
                worker.stop(restore);
            }
        }
    }

    pub(crate) fn unmute_steam_in(root: &Path) {
        if !is_managed_root(root) {
            return;
        }
        let Some(_com) = Com::enter() else { return };
        let Ok((_, managers)) = managers() else {
            return;
        };
        for manager in managers {
            for_sessions(&manager, |session| {
                if let Ok(control) = session.cast::<IAudioSessionControl2>() {
                    if single_pid(&control).is_some_and(|pid| owns_session(root, pid)) {
                        if let Ok(volume) = session.cast::<ISimpleAudioVolume>() {
                            unsafe {
                                let _ = volume.SetMute(false, std::ptr::null());
                            }
                        }
                    }
                }
            });
        }
    }
}

#[cfg(not(any(test, feature = "previews")))]
pub(crate) use imp::unmute_steam_in;
pub(crate) use imp::{start_muting, stop_muting};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_audio_retries_failures_and_confirms_the_effect_of_a_write() {
        let mut mute = Mute::Pending;
        mute.refresh(|| Some(1), |_| None, |_| panic!("unknown prior volume"));
        assert!(matches!(mute, Mute::Pending));
        mute.refresh(|| Some(2), |_| Some(false), |_| false);
        assert!(matches!(mute, Mute::Pending));
        mute.refresh(|| Some(3), |_| Some(false), |_| true);
        assert!(matches!(mute, Mute::Pending));
        let off = std::cell::Cell::new(false);
        mute.refresh(
            || Some(4),
            |_| Some(off.get()),
            |_| {
                off.set(true);
                true
            },
        );
        assert!(matches!(mute, Mute::Applied(4, true)));
        off.set(false);
        mute.refresh(
            || panic!(),
            |_| Some(off.get()),
            |_| panic!("manual unmute"),
        );
        assert!(matches!(mute, Mute::Released));
        mute.refresh(|| panic!(), |_| panic!(), |_| panic!());
    }

    #[test]
    fn steam_audio_keeps_restore_handle_when_readback_is_temporarily_unavailable() {
        let first = std::cell::Cell::new(Some(false));
        let mut mute = Mute::Pending;
        mute.refresh(|| Some(7), |_| first.take(), |_| true);
        assert!(matches!(mute, Mute::Applied(7, false)));
        mute.refresh(|| panic!(), |saved| Some(*saved == 7), |_| panic!());
        assert!(matches!(mute, Mute::Applied(7, true)));
    }

    #[test]
    fn steam_audio_leaves_an_already_muted_session_alone() {
        let mut session = Mute::Pending;
        session.refresh(|| Some(1), |_| Some(true), |_| panic!("already muted"));
        assert!(matches!(session, Mute::AlreadyMuted));
        session.refresh(|| panic!(), |_| panic!(), |_| panic!());
    }

    #[test]
    fn steam_audio_preparation_arms_the_worker_before_launch() {
        let (seen, events) = mpsc::channel();
        let worker = launch_worker(move |ready| {
            seen.send(()).unwrap();
            let _ = ready.send(());
        })
        .unwrap();
        assert_eq!(events.try_recv(), Ok(()));
        worker.join().unwrap();
    }

    #[test]
    fn steam_audio_unavailable_service_skips_the_worker() {
        assert!(launch_worker(|_| {}).is_none());
    }

    #[test]
    fn steam_audio_matcher_targets_only_client_processes_in_root() {
        let root = Path::new(r"C:\DASH\Steam");
        assert!(matches!(
            image_kind(r"c:\dash\steam\steam.exe", root),
            Some(Image::Steam)
        ));
        assert!(matches!(
            image_kind(r"C:\DASH\Steam\bin\cef\cef.win64\steamwebhelper.exe", root),
            Some(Image::WebHelper)
        ));
        for path in [
            r"C:\Program Files (x86)\Steam\steam.exe",
            r"C:\Program Files (x86)\Steam\bin\cef\cef.win64\steamwebhelper.exe",
            r"C:\DASH\Steam\steamapps\common\Deadlock\game\bin\win64\deadlock.exe",
            r"C:\DASH\Steam\steamapps\common\Test\steam.exe",
            r"C:\DASH\Steam\steamapps\common\Test\steamwebhelper.exe",
            r"C:\DASH\Steam\bin\cef\..\steamwebhelper.exe",
            r"C:\DASH\Steam-Copy\steam.exe",
            r"D:\Other\steamwebhelper.exe",
        ] {
            assert!(image_kind(path, root).is_none());
        }
        assert!(image_kind(r"C:\steam.exe", Path::new("")).is_none());
    }
}
