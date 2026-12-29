//! The decoder lives in its own MTA. Only the newest frame can wait for GPUI.
use crate::{product_data::Media, Cx, Launcher, Page};
use gpui::RenderImage;
use std::{
    sync::{
        atomic::{AtomicU64, AtomicU8, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{IInspectable, Interface, Result as WinResult, HSTRING},
    Foundation::{TimeSpan, TypedEventHandler, Uri},
    Graphics::DirectX::Direct3D11::IDirect3DSurface,
    Media::{
        Core::MediaSource,
        Playback::{MediaPlaybackState, MediaPlayer, MediaPlayerFailedEventArgs},
    },
    Win32::{
        Foundation::{E_FAIL, HMODULE},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGIAdapter, IDXGISurface,
            },
        },
        System::WinRT::{
            Direct3D11::CreateDirect3D11SurfaceFromDXGISurface, RoInitialize, RoUninitialize,
            RO_INIT_MULTITHREADED,
        },
    },
};

#[derive(Clone, Copy)]
pub enum Control {
    Toggle,
    Mute,
    Seek(f64),
    Fullscreen,
    Stop,
}

#[derive(Default)]
pub struct Player {
    target: Option<(usize, usize)>,
    pub(crate) couch: Option<u64>,
    stream: Option<Stream>,
    pub frame: Option<Arc<RenderImage>>,
    pub error: Option<&'static str>,
    pub playing: bool,
    pub muted: bool,
    pub buffering: bool,
    pub fullscreen: bool,
    pub elapsed: f64,
    pub duration: f64,
}

impl Player {
    pub fn matches(&self, game: usize, media: usize) -> bool {
        self.target == Some((game, media))
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn still(game: usize, index: usize, ticket: u64) -> Self {
        Self {
            target: Some((game, index)),
            couch: Some(ticket),
            muted: true,
            elapsed: 34.,
            duration: 138.,
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn capture_controls(&mut self) -> mpsc::Receiver<Control> {
        let (controls, commands) = mpsc::sync_channel(12);
        let (_, updates) = async_channel::bounded(1);
        self.stream = Some(Stream {
            id: 0,
            controls,
            updates,
        });
        commands
    }

    #[cfg(feature = "previews")]
    pub fn preview(game: usize, media: usize, frame: Arc<RenderImage>) -> Self {
        Self {
            target: Some((game, media)),
            frame: Some(frame),
            muted: true,
            playing: true,
            elapsed: 18.,
            duration: 138.,
            ..Default::default()
        }
    }

    fn clear(&mut self, cx: &mut Cx) {
        self.stream.take();
        if let Some(frame) = self.frame.take() {
            cx.drop_image(frame, None);
        }
        *self = Self::default();
    }
}

impl Launcher {
    pub fn play_trailer(&mut self, game: usize, index: usize, urls: Vec<String>, cx: &mut Cx) {
        if self.rt.couch.active
            || self.page != Page::Game(game)
            || !self.on_store_product(game)
            || self.studio.media_index != index
        {
            return;
        }
        self.start_trailer(game, index, &urls, None, cx);
    }

    pub(crate) fn play_couch_trailer(&mut self, ticket: u64, cx: &mut Cx) {
        let Some((game, index, item)) = self.couch_clip(ticket) else {
            return;
        };
        let urls = movie_sources(item).to_vec();
        self.start_trailer(game, index, &urls, Some(ticket), cx);
    }

    pub(crate) fn couch_trailer_current(&self) -> bool {
        let player = &self.rt.video;
        player
            .couch
            .and_then(|ticket| self.couch_clip(ticket))
            .is_some_and(|(game, index, _)| player.matches(game, index))
    }

    fn start_trailer(
        &mut self,
        game: usize,
        index: usize,
        urls: &[String],
        couch: Option<u64>,
        cx: &mut Cx,
    ) {
        let Some(uid) = self.games.get(game).map(|g| g.uid.clone()) else {
            return;
        };
        let player = &mut self.rt.video;
        player.clear(cx);
        player.target = Some((game, index));
        player.couch = couch;
        player.muted = true;
        let Some((stream, rx)) = Stream::start(urls, false) else {
            player.error = Some("Трейлер недоступен");
            cx.notify();
            return;
        };
        let id = stream.id;
        player.stream = Some(stream);
        player.buffering = true;
        player.playing = true;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            while let Ok(update) = rx.recv().await {
                let keep = weak.update(cx, |app, cx| {
                    if app.rt.video.stream.as_ref().is_none_or(|s| s.id != id) {
                        return false;
                    }
                    let current = if couch.is_some() {
                        app.couch_trailer_current()
                    } else {
                        !app.rt.couch.active
                            && app.page == Page::Game(game)
                            && app.games.get(game).is_some_and(|g| g.uid == uid)
                            && app.studio.media_index == index
                            && app.on_store_product(game)
                    };
                    if !current {
                        app.rt.video.clear(cx);
                        cx.notify();
                        return false;
                    }
                    let player = &mut app.rt.video;
                    let mut redraw = player.playing != update.playing
                        || player.muted != update.muted
                        || player.buffering != update.buffering
                        || player.duration != update.duration
                        || (player.elapsed - update.elapsed).abs() > 0.05;
                    if let Some(frame) = update.frame {
                        if let Some(previous) = player.frame.replace(frame) {
                            cx.drop_image(previous, None);
                        }
                        redraw = true;
                    }
                    player.elapsed = update.elapsed;
                    player.duration = update.duration;
                    player.playing = update.playing;
                    player.muted = update.muted;
                    player.buffering = update.buffering;
                    if update.failed {
                        player.error = Some("Не удалось воспроизвести трейлер");
                        player.stream = None;
                        player.fullscreen = false;
                        if let Some(frame) = player.frame.take() {
                            cx.drop_image(frame, None);
                        }
                        redraw = true;
                    }
                    if redraw {
                        cx.notify();
                    }
                    !update.failed
                });
                if keep.ok() != Some(true) {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn control_video(&mut self, action: Control, cx: &mut Cx) {
        let player = &mut self.rt.video;
        if player.target.is_none() {
            return;
        }
        match action {
            Control::Stop => player.clear(cx),
            Control::Fullscreen => player.fullscreen = !player.fullscreen,
            _ => {
                if let Some(stream) = &player.stream {
                    let _ = stream.controls.try_send(action);
                }
            }
        }
        cx.notify();
    }
}

#[derive(Default)]
pub struct Loop {
    pub(crate) urls: Vec<String>,
    stream: Option<Stream>,
    pub frame: Option<Arc<RenderImage>>,
}
impl Loop {
    pub fn clear(&mut self, cx: &mut Cx) {
        self.urls.clear();
        self.stream.take();
        if let Some(frame) = self.frame.take() {
            cx.drop_image(frame, None);
        }
    }
    pub fn update(&mut self, urls: &[String], cx: &mut Cx) {
        self.update_target(urls, |app| &mut app.rt.decorations.background, cx);
    }
    pub fn update_avatar(&mut self, urls: &[String], cx: &mut Cx) {
        self.update_target(urls, |app| &mut app.rt.decorations.avatar_video, cx);
    }
    pub(crate) fn update_target(
        &mut self,
        urls: &[String],
        target: fn(&mut Launcher) -> &mut Self,
        cx: &mut Cx,
    ) {
        if self.urls == urls {
            return;
        }
        self.clear(cx);
        self.urls = urls.to_vec();
        let Some((stream, rx)) = Stream::start(urls, true) else {
            return;
        };
        let id = stream.id;
        self.stream = Some(stream);
        cx.spawn(async move |weak, cx| {
            while let Ok(update) = rx.recv().await {
                if weak
                    .update(cx, |app, cx| {
                        let background = target(app);
                        if background.stream.as_ref().is_none_or(|s| s.id != id) {
                            return false;
                        }
                        if update.failed {
                            background.stream = None;
                            if let Some(frame) = background.frame.take() {
                                cx.drop_image(frame, None);
                                cx.notify();
                            }
                            return false;
                        }
                        if let Some(frame) = update.frame {
                            if let Some(previous) = background.frame.replace(frame) {
                                cx.drop_image(previous, None);
                            }
                            cx.notify();
                        }
                        true
                    })
                    .ok()
                    != Some(true)
                {
                    break;
                }
            }
        })
        .detach();
    }
}

pub(crate) fn movie_sources(item: &Media) -> &[String] {
    if item.sources.is_empty() {
        std::slice::from_ref(&item.url)
    } else {
        &item.sources
    }
}

pub(crate) fn playable(item: &Media) -> bool {
    item.video && movie_sources(item).iter().any(|url| trusted_media(url))
}

fn trusted_media(value: &str) -> bool {
    if value.len() > 4096 || value.chars().any(|c| c.is_control() || c == '\\') {
        return false;
    }
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && (["steamstatic.com", "steamcontent.com", "steampowered.com"]
            .iter()
            .any(|base| host == *base || host.strip_suffix(base).is_some_and(|s| s.ends_with('.')))
            || matches!(
                host,
                "steamcdn-a.akamaihd.net"
                    | "media-cdn.epicgames.com"
                    | "epic-games-store-cdn.qstv.on.epicgames.com"
            ))
        && url.path().rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mp4" | "webm" | "m3u8" | "mpd"
            )
        })
}

struct Stream {
    id: u64,
    controls: mpsc::SyncSender<Control>,
    updates: async_channel::Receiver<Update>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        // A saturated controls queue must never keep playing after navigation.
        self.updates.close();
        let _ = self.controls.try_send(Control::Stop);
    }
}

#[derive(Default)]
struct Update {
    frame: Option<Arc<RenderImage>>,
    elapsed: f64,
    duration: f64,
    playing: bool,
    muted: bool,
    buffering: bool,
    failed: bool,
}

impl Stream {
    fn start(urls: &[String], background: bool) -> Option<(Self, async_channel::Receiver<Update>)> {
        if cfg!(any(test, feature = "previews")) {
            return None;
        }
        let mut sources = Vec::new();
        for uri in urls.iter().filter(|url| trusted_media(url)) {
            if !sources.contains(uri) {
                sources.push(uri.clone());
            }
            if sources.len() == 4 {
                break;
            }
        }
        if sources.is_empty() {
            return None;
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (controls, commands) = mpsc::sync_channel(12);
        let (tx, rx) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("DASH media".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _apartment = Apartment::init()?;
                    for uri in sources {
                        if tx.is_closed() {
                            return Ok(());
                        }
                        match decode(&uri, background, &commands, &tx) {
                            Ok(()) => return Ok(()),
                            Err(e) => {
                                crate::native::log(&format!("WinRT media 0x{:08X}", e.code().0))
                            }
                        }
                    }
                    Err(windows::core::Error::from(E_FAIL))
                }));
                if !matches!(result, Ok(Ok(()))) {
                    let _ = tx.force_send(Update {
                        failed: true,
                        muted: true,
                        ..Default::default()
                    });
                }
            })
            .ok()?;
        Some((
            Self {
                id,
                controls,
                updates: rx.clone(),
            },
            rx,
        ))
    }
}
struct Apartment;
impl Apartment {
    fn init() -> WinResult<Self> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
        }
    }
}
struct NativePlayer(MediaPlayer);
impl Drop for NativePlayer {
    fn drop(&mut self) {
        let _ = self.0.SetIsMuted(true);
        let _ = self.0.Close();
    }
}
fn seek_ticks(fraction: f64, duration: i64) -> Option<i64> {
    (fraction.is_finite() && duration > 0)
        .then(|| (fraction.clamp(0., 1.) * duration as f64) as i64)
}

fn decode(
    url: &str,
    background: bool,
    commands: &mpsc::Receiver<Control>,
    tx: &async_channel::Sender<Update>,
) -> WinResult<()> {
    const FRAME: u8 = 1;
    const FAILED: u8 = 2;
    const ENDED: u8 = 4;
    let pending = Arc::new(AtomicU8::new(0));
    let player = NativePlayer(MediaPlayer::new()?);
    let media = &player.0;
    media.SetAutoPlay(false)?;
    media.SetIsMuted(true)?;
    media.SetIsLoopingEnabled(background)?;
    media.SetIsVideoFrameServerEnabled(true)?;
    if let Ok(manager) = media.CommandManager() {
        let _ = manager.SetIsEnabled(false);
    }
    let failed = Arc::new(std::sync::atomic::AtomicI32::new(E_FAIL.0));
    let code = failed.clone();
    let signal = pending.clone();
    media.MediaFailed(
        &TypedEventHandler::<MediaPlayer, MediaPlayerFailedEventArgs>::new(move |_, args| {
            if let Some(error) = args
                .as_ref()
                .and_then(|a| a.ExtendedErrorCode().ok())
                .filter(|x| x.is_err())
            {
                code.store(error.0, Ordering::Relaxed);
            }
            signal.fetch_or(FAILED, Ordering::Release);
            Ok(())
        }),
    )?;
    let signal = pending.clone();
    media.MediaEnded(&TypedEventHandler::<MediaPlayer, IInspectable>::new(
        move |_, _| {
            signal.fetch_or(ENDED, Ordering::Release);
            Ok(())
        },
    ))?;
    let signal = pending.clone();
    media.VideoFrameAvailable(&TypedEventHandler::<MediaPlayer, IInspectable>::new(
        move |_, _| {
            signal.fetch_or(FRAME, Ordering::Release);
            Ok(())
        },
    ))?;
    let session = media.PlaybackSession()?;
    let source = MediaSource::CreateFromUri(&Uri::CreateUri(&HSTRING::from(url))?)?;
    media.SetSource(&source)?;
    #[cfg(test)]
    assert!(media.IsMuted()?, "Media test must start muted");
    media.Play()?;
    let mut surface = None;
    let mut last_frame = Instant::now();
    let mut sent = None;
    let mut playing = true;
    let mut ended = false;
    let mut muted = true;
    let mut frame_due = false;
    let frame_interval = Duration::from_secs_f64(if background { 1. / 18. } else { 1. / 30. });
    loop {
        if tx.is_closed() {
            return Ok(());
        }
        let signals = pending.swap(0, Ordering::AcqRel);
        if signals & FAILED != 0 {
            return Err(windows::core::HRESULT(failed.load(Ordering::Relaxed)).into());
        }
        if signals & ENDED != 0 && !background {
            playing = false;
            ended = true;
        }
        frame_due |= signals & FRAME != 0;
        let state = session.PlaybackState()?;
        let duration = session
            .NaturalDuration()
            .unwrap_or_default()
            .Duration
            .max(0);
        let mut frame = None;
        if frame_due
            && (surface.is_none() || last_frame.elapsed() >= frame_interval)
            && !tx.is_full()
        {
            let (w, h) = (session.NaturalVideoWidth()?, session.NaturalVideoHeight()?);
            if let Some(size) = frame_size(w, h, background) {
                if surface.as_ref().is_none_or(|d: &Surface| d.size != size) {
                    surface = Some(Surface::new(size)?);
                }
                if let Some(dest) = &surface {
                    frame = Some(dest.capture(media)?);
                    last_frame = Instant::now();
                    frame_due = false;
                }
            }
        }
        if playing && last_frame.elapsed() > Duration::from_secs(14) {
            return Err(E_FAIL.into());
        }
        if frame.is_some()
            || (!background
                && sent.is_none_or(|at: Instant| at.elapsed() >= Duration::from_millis(150)))
        {
            let elapsed = if ended {
                duration
            } else {
                session.Position().unwrap_or_default().Duration.max(0)
            };
            let buffering = playing
                && (surface.is_none()
                    || matches!(
                        state,
                        MediaPlaybackState::Opening | MediaPlaybackState::Buffering
                    ));
            let _ = tx.try_send(Update {
                frame,
                elapsed: elapsed as f64 / 1e7,
                duration: duration as f64 / 1e7,
                playing,
                muted,
                buffering,
                failed: false,
            });
            sent = Some(Instant::now());
        }
        let delay = if !playing && !frame_due {
            Duration::from_millis(90)
        } else if surface.is_none() {
            Duration::from_millis(25)
        } else {
            frame_interval
                .saturating_sub(last_frame.elapsed())
                .max(Duration::from_millis(9))
        };
        let command = commands.recv_timeout(delay);
        if tx.is_closed() {
            return Ok(());
        }
        match command {
            Err(mpsc::RecvTimeoutError::Disconnected) | Ok(Control::Stop) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) | Ok(Control::Fullscreen) => continue,
            Ok(Control::Toggle) => {
                if playing {
                    media.Pause()?;
                } else {
                    if ended {
                        session.SetPosition(TimeSpan { Duration: 0 })?;
                        ended = false;
                    }
                    last_frame = Instant::now();
                    media.Play()?;
                }
                playing = !playing;
            }
            Ok(Control::Mute) => {
                if !background {
                    muted = !muted;
                    media.SetIsMuted(muted)?;
                }
            }
            Ok(Control::Seek(fraction)) => {
                if let Some(ticks) = seek_ticks(fraction, duration) {
                    session.SetPosition(TimeSpan { Duration: ticks })?;
                    last_frame = Instant::now();
                    ended = false;
                }
            }
        }
        sent = None;
    }
}

fn frame_size(w: u32, h: u32, background: bool) -> Option<(u32, u32)> {
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return None;
    }
    let max = if background { 800. } else { 1280. };
    let scale = (max / w as f64).min(max * 9. / 16. / h as f64).min(1.);
    Some((
        ((w as f64 * scale).round() as u32).max(1),
        ((h as f64 * scale).round() as u32).max(1),
    ))
}

struct Surface {
    size: (u32, u32),
    context: ID3D11DeviceContext,
    target: ID3D11Texture2D,
    readback: ID3D11Texture2D,
    surface: IDirect3DSurface,
}
impl Surface {
    fn new((width, height): (u32, u32)) -> WinResult<Self> {
        let mut device = None;
        let mut context = None;
        for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            if unsafe {
                D3D11CreateDevice(
                    None::<&IDXGIAdapter>,
                    driver,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            }
            .is_ok()
            {
                break;
            }
        }
        let device = device.ok_or(E_FAIL)?;
        let context = context.ok_or(E_FAIL)?;
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let mut target = None;
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut target))?;
        }
        let target = target.ok_or(E_FAIL)?;
        let dxgi: IDXGISurface = target.cast()?;
        let surface = unsafe { CreateDirect3D11SurfaceFromDXGISurface(&dxgi)? }.cast()?;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut readback = None;
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut readback))?;
        }
        Ok(Self {
            size: (width, height),
            context,
            target,
            readback: readback.ok_or(E_FAIL)?,
            surface,
        })
    }
    fn capture(&self, media: &MediaPlayer) -> WinResult<Arc<RenderImage>> {
        media.CopyFrameToVideoSurface(&self.surface)?;
        let (w, h) = self.size;
        let mut image = image::RgbaImage::new(w, h);
        let row = w as usize * 4;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // The staging texture is always BGRA8, also the byte order required by GPUI.
        // Respect the driver's stride and never lend mapped bytes to another thread.
        unsafe {
            self.context.CopyResource(&self.readback, &self.target);
            self.context
                .Map(&self.readback, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let stride = mapped.RowPitch as usize;
            if stride < row || mapped.pData.is_null() {
                self.context.Unmap(&self.readback, 0);
                return Err(E_FAIL.into());
            }
            for (y, dest) in image.as_mut().chunks_exact_mut(row).enumerate() {
                std::ptr::copy_nonoverlapping(
                    mapped.pData.cast::<u8>().add(y * stride),
                    dest.as_mut_ptr(),
                    row,
                );
            }
            self.context.Unmap(&self.readback, 0);
        }
        Ok(Arc::new(RenderImage::new([image::Frame::new(image)])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movie_source_fallback_only_uses_the_primary_url_when_there_are_no_alternates() {
        let mut item = Media {
            video: true,
            url: "https://media-cdn.epicgames.com/game/clip.mp4".into(),
            sources: vec!["file:///local.mp4".into()],
            ..Default::default()
        };
        assert!(!playable(&item));
        item.sources
            .push("https://cdn.steamstatic.com/game/clip.m3u8".into());
        assert!(playable(&item));
        item.sources.clear();
        assert!(playable(&item));
        assert_eq!(movie_sources(&item), std::slice::from_ref(&item.url));
        item.video = false;
        assert!(!playable(&item));
    }

    #[test]
    fn saturated_controls_still_close_the_decoder_output_on_drop() {
        let (tx, updates) = async_channel::bounded(1);
        let (controls, _rx) = mpsc::sync_channel(1);
        controls.try_send(Control::Mute).ok().unwrap();
        let stream = Stream {
            id: 1,
            controls,
            updates,
        };
        let consumer = stream.updates.clone();
        drop(stream);
        assert!(tx.is_closed() && consumer.is_closed());
    }
    #[test]
    #[ignore = "requires DASH_TEST_SILENT_VIDEO pointing at a synthetic silent MP4 under TEMP"]
    fn silent_local_mp4() {
        // A 4-5 second ffmpeg testsrc2 clip, H.264, no audio. The file URL never
        // passes through or relaxes Stream::start's production HTTPS allowlist.
        let path = std::path::PathBuf::from(
            std::env::var_os("DASH_TEST_SILENT_VIDEO")
                .expect("Set DASH_TEST_SILENT_VIDEO to a silent test MP4 in TEMP"),
        );
        assert!(
            path.is_absolute()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("mp4"))
        );
        assert!(path
            .canonicalize()
            .unwrap()
            .starts_with(std::env::temp_dir().canonicalize().unwrap()));
        assert!(path.is_file() && path.metadata().unwrap().len() < 32 * 1024 * 1024);
        let data = std::fs::read(&path).unwrap();
        assert!(
            data.get(4..8) == Some(b"ftyp") && !data.windows(4).any(|s| s == b"soun"),
            "Expected an MP4 without an audio handler"
        );
        let uri = url::Url::from_file_path(path).unwrap();
        assert!(uri.host_str().is_none() && !trusted_media(uri.as_str()));
        let (control, commands) = mpsc::sync_channel(4);
        let (tx, rx) = async_channel::bounded(1);
        let worker = std::thread::spawn(move || {
            let _apartment = Apartment::init().unwrap();
            decode(uri.as_str(), false, &commands, &tx).expect("WinRT silent video decode");
        });
        let start = Instant::now();
        let next = || loop {
            assert!(start.elapsed() < Duration::from_secs(25), "Video timeout");
            match rx.try_recv() {
                Ok(update) => {
                    assert!(update.muted && !update.failed);
                    break update;
                }
                Err(async_channel::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(async_channel::TryRecvError::Closed) => {
                    panic!("WinRT stopped before finishing the test")
                }
            }
        };
        let mut first: Option<Vec<u8>> = None;
        let mut frames = 0;
        let duration = loop {
            let state = next();
            if let Some(frame) = state.frame {
                frames += 1;
                let bytes = frame.as_bytes(0).expect("BGRA texture");
                let pixels: Vec<_> = bytes
                    .chunks_exact(4)
                    .step_by(43)
                    .flat_map(|p| p.iter().copied())
                    .collect();
                assert!(
                    pixels
                        .chunks_exact(4)
                        .any(|p| p[3] > 0 && p[..3].iter().any(|v| *v > 15)),
                    "Only black or transparent pixels"
                );
                if let Some(prev) = &first {
                    if frames >= 3 && *prev != pixels && state.elapsed > 0.1 && state.duration > 1.0
                    {
                        assert!(state.playing);
                        break state.duration;
                    }
                } else {
                    first = Some(pixels);
                }
            }
        };
        control.send(Control::Toggle).unwrap();
        while next().playing {}
        let paused = next();
        let still = next();
        assert!(!paused.playing && !still.playing && (paused.elapsed - still.elapsed).abs() < 0.05);
        control.send(Control::Seek(0.65)).unwrap();
        loop {
            let state = next();
            if !state.playing && (state.elapsed - duration * 0.65).abs() < 0.6 {
                break;
            }
        }
        control.send(Control::Toggle).unwrap();
        let mut resumed = false;
        loop {
            let state = next();
            if state.playing && state.frame.is_some() {
                resumed = true;
                frames += 1;
            }
            if resumed && !state.playing && (state.elapsed - duration).abs() < 0.1 {
                break;
            }
        }
        control.send(Control::Stop).unwrap();
        worker.join().unwrap();
        eprintln!(
            "WinRT silent MP4 {duration:.2}s, {frames} frames checked, pause/seek/resume/end OK"
        );
    }

    #[test]
    fn allow_only_catalog_media() {
        for good in [
            "https://video.akamai.steamstatic.com/store_trailers/1091500/1/hls_264_master.m3u8?t=1",
            "https://steamcdn-a.akamaihd.net/steam/apps/1/movie.mp4",
            "https://media-cdn.epicgames.com/uuid/uuid.mpd",
            "https://epic-games-store-cdn.qstv.on.epicgames.com/output/uuid/output.mp4",
            "https://cdn.fastly.steamstatic.com/steamcommunity/public/images/items/1/f.webm",
        ] {
            assert!(trusted_media(good))
        }
        for bad in [
            "http://video.steamstatic.com/x.mp4",
            "https://badsteamstatic.com/x.mp4",
            "https://steamstatic.com.example.org/x.mp4",
            "https://abc@steamstatic.com/x.mp4",
            "https://video.steamstatic.com:444/x.mp4",
            "file:///c:/private.mp4",
            "https://media-cdn.epicgames.com/path/no.html?play=x.mpd",
            "https://media-cdn.epicgames.com/\\x.mp4",
        ] {
            assert!(!trusted_media(bad))
        }
    }
    #[test]
    fn bound_frames_and_preserve_aspect() {
        assert_eq!(frame_size(0, 1080, false), None);
        assert_eq!(frame_size(3840, 2160, false), Some((1280, 720)));
        assert_eq!(frame_size(1920, 1080, true), Some((800, 450)));
        assert_eq!(frame_size(600, 800, false), Some((540, 720)));
        assert_eq!(frame_size(640, 360, false), Some((640, 360)));
    }
    #[test]
    fn invalid_seeks_do_not_reset_the_clip() {
        assert_eq!(seek_ticks(f64::NAN, 20), None);
        assert_eq!(seek_ticks(0.9, 0), None);
        assert_eq!(seek_ticks(0.25, 200), Some(50));
        assert_eq!(seek_ticks(1.2, 200), Some(200));
    }
}
