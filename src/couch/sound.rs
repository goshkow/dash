//! Short, embedded Big Picture cues. No disk reads, audio initialization or
//! waits on the GPUI thread. The messenger reuses the XAudio2 device type
//! with its own lifetime, so cancelling a ring never cuts off a menu cue.
use super::Launcher;
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::core::{s, w};
use windows_sys::Win32::{
    Foundation::FreeLibrary,
    System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
};
use wv_windows::Win32::{
    Media::Audio::{AudioCategory_GameEffects, XAudio2::*, WAVEFORMATEX},
    System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cue {
    Move,
    Confirm,
    Back,
    Section,
    Open,
    Close,
}

impl Cue {
    // Mono signed 16-bit PCM, 48 kHz. XAudio2 can retain these buffers.
    fn pcm(self) -> &'static [u8] {
        match self {
            Self::Move => include_bytes!("../../assets/sounds/move.pcm"),
            Self::Confirm => include_bytes!("../../assets/sounds/confirm.pcm"),
            Self::Back => include_bytes!("../../assets/sounds/back.pcm"),
            Self::Section => include_bytes!("../../assets/sounds/section.pcm"),
            Self::Open => include_bytes!("../../assets/sounds/open.pcm"),
            Self::Close => include_bytes!("../../assets/sounds/close.pcm"),
        }
    }
}

#[derive(Default)]
struct Pace(Option<(Cue, Instant)>);

impl Pace {
    fn gain(&mut self, cue: Cue, volume: u8, now: Instant) -> Option<f32> {
        if volume == 0 {
            self.0 = None;
            return None;
        }
        let mut gain = volume.min(100) as f32 * 0.01;
        if let Some((last, time)) = self.0 {
            let ms = now.saturating_duration_since(time).as_millis();
            if cue == last && ms < if cue == Cue::Move { 92 } else { 42 } {
                return None;
            }
            if cue == Cue::Move && ms < 210 {
                gain *= 0.54;
            }
        }
        self.0 = Some((cue, now));
        Some(gain)
    }
}

type Event = (Cue, u8, Instant);

impl Launcher {
    pub(super) fn couch_cue(&self, cue: Cue) {
        if cfg!(any(test, feature = "previews")) || self.demo {
            return;
        }
        static PIPE: OnceLock<Option<mpsc::SyncSender<Event>>> = OnceLock::new();
        let volume = self.rt.prefs.couch_volume();
        if volume == 0 && PIPE.get().is_none() {
            return;
        }
        if let Some(tx) = PIPE.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel(8);
            std::thread::Builder::new()
                .name("dash-ui-audio".into())
                .spawn(move || worker(rx))
                .ok()
                .map(|_| tx)
        }) {
            let _ = tx.try_send((cue, volume, Instant::now()));
        }
    }
}

fn worker(rx: mpsc::Receiver<Event>) {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    let mut device = None;
    let mut pace = Pace::default();
    let mut retry = Instant::now();
    loop {
        // Release the endpoint after the closing tail or inactivity.
        let delay = if matches!(pace.0, Some((Cue::Close, _))) {
            1
        } else {
            45
        };
        let event = if device.is_some() {
            rx.recv_timeout(Duration::from_secs(delay)).ok()
        } else {
            match rx.recv() {
                Ok(value) => Some(value),
                Err(_) => break,
            }
        };
        let Some((cue, level, sent)) = event else {
            device = None;
            continue;
        };
        if level == 0 {
            device = None;
            pace = Pace::default();
            continue;
        }
        if sent.elapsed() > Duration::from_millis(120) || Instant::now() < retry {
            continue;
        }
        let Some(gain) = pace.gain(cue, level, sent) else {
            continue;
        };
        if device.is_none() {
            device = Device::open();
        }
        if !device.as_mut().is_some_and(|d| d.play(cue, gain).is_ok()) {
            device = None;
            retry = Instant::now() + Duration::from_secs(2);
        }
    }
    drop(device);
    unsafe { CoUninitialize() };
}

// Resolve the system entry point once. A missing audio component should never
// prevent the launcher from starting. Only the worker touches this device.
type Create =
    unsafe extern "system" fn(*mut *mut std::ffi::c_void, u32, u32) -> windows_core::HRESULT;
fn factory() -> Option<Create> {
    static CREATE: OnceLock<Option<Create>> = OnceLock::new();
    *CREATE.get_or_init(|| unsafe {
        let module = LoadLibraryExW(
            w!("xaudio2_9.dll"),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if module.is_null() {
            return None;
        }
        if let Some(f) = GetProcAddress(module, s!("XAudio2Create")) {
            // Keep the module reference for the lifetime of the cached entry point.
            return Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                Create,
            >(f));
        }
        FreeLibrary(module);
        None
    })
}

pub(crate) struct Device {
    engine: IXAudio2,
    master: IXAudio2MasteringVoice,
    voices: Vec<IXAudio2SourceVoice>,
}

impl Device {
    pub(crate) fn open() -> Option<Self> {
        use windows_core::Interface;
        unsafe {
            let mut raw = std::ptr::null_mut();
            factory()?(&mut raw, 0, XAUDIO2_DEFAULT_PROCESSOR)
                .ok()
                .ok()?;
            if raw.is_null() {
                return None;
            }
            let engine = IXAudio2::from_raw(raw);
            let mut master = None;
            engine
                .CreateMasteringVoice(
                    &mut master,
                    0,
                    0,
                    0,
                    windows_core::PCWSTR::null(),
                    None,
                    AudioCategory_GameEffects,
                )
                .ok()?;
            Some(Self {
                engine,
                master: master?,
                voices: Vec::with_capacity(5),
            })
        }
    }

    fn play(&mut self, cue: Cue, gain: f32) -> windows_core::Result<()> {
        self.play_pcm(cue.pcm(), gain)
    }

    /// XAudio2 borrows the immutable 48 kHz mono i16 samples until drained.
    pub(crate) fn play_pcm(
        &mut self,
        samples: &'static [u8],
        gain: f32,
    ) -> windows_core::Result<()> {
        // Mix tails without cutting off the last gesture or queueing clicks.
        unsafe {
            let index = self.voices.iter().position(|v| {
                let mut state = XAUDIO2_VOICE_STATE::default();
                v.GetState(&mut state, XAUDIO2_VOICE_NOSAMPLESPLAYED);
                state.BuffersQueued == 0
            });
            let voice = if let Some(i) = index {
                &self.voices[i]
            } else {
                if self.voices.len() >= 5 {
                    return Ok(());
                }
                let format = WAVEFORMATEX {
                    wFormatTag: 1,
                    nChannels: 1,
                    nSamplesPerSec: 48_000,
                    nAvgBytesPerSec: 96_000,
                    nBlockAlign: 2,
                    wBitsPerSample: 16,
                    cbSize: 0,
                };
                let mut source = None;
                self.engine
                    .CreateSourceVoice(&mut source, &format, 0, 1., None, None, None)?;
                let voice = source.ok_or_else(windows_core::Error::empty)?;
                self.voices.push(voice);
                let voice = self.voices.last().unwrap();
                voice.Start(0, 0)?;
                voice
            };
            voice.SetVolume(gain, 0)?;
            voice.SubmitSourceBuffer(
                &XAUDIO2_BUFFER {
                    Flags: XAUDIO2_END_OF_STREAM,
                    AudioBytes: samples.len() as u32,
                    pAudioData: samples.as_ptr(),
                    ..Default::default()
                },
                None,
            )
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            for voice in self.voices.drain(..) {
                voice.DestroyVoice();
            }
            self.master.DestroyVoice();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Cue::*;

    #[test]
    #[ignore = "requires a Windows audio endpoint; private XAudio2 mix is muted before playback"]
    fn muted_device_drains_and_reuses_all_six_cues() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        {
            let mut device = Device::open().expect("XAudio2 render device");
            // Only our private mix is silenced. Do not touch the system mixer.
            unsafe { device.master.SetVolume(0., 0).unwrap() };
            let mut expected = 0;
            for cue in [Open, Move, Section, Confirm, Back, Close] {
                device.play(cue, 0.4).unwrap();
                expected += cue.pcm().len() as u64 / 2;
                let start = Instant::now();
                loop {
                    let mut state = XAUDIO2_VOICE_STATE::default();
                    unsafe { device.voices[0].GetState(&mut state, 0) };
                    if state.BuffersQueued == 0 {
                        break;
                    }
                    assert!(start.elapsed() < Duration::from_secs(3));
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert_eq!(device.voices.len(), 1);
            }
            assert!(expected > 80_000);
            device.play(Move, 0.4).unwrap();
            device.play(Back, 0.4).unwrap();
            assert_eq!(device.voices.len(), 2);
        }
        unsafe { CoUninitialize() };
    }

    #[test]
    fn held_input_is_quieter_and_never_swallows_confirmation_or_back() {
        let mut p = Pace::default();
        let now = Instant::now();
        let mut play = |cue, vol, ms| p.gain(cue, vol, now + Duration::from_millis(ms));
        let first = play(Move, 40, 0).unwrap();
        assert_eq!(play(Move, 40, 50), None);
        assert!(play(Move, 40, 100).unwrap() < first);
        assert_eq!(play(Confirm, 40, 101), Some(first));
        assert_eq!(play(Back, 40, 120), Some(first));
        assert_eq!(play(Section, 0, 121), None);
        assert_eq!(play(Move, 40, 122), Some(first));
    }

    #[test]
    fn cues_are_short_distinct_and_leave_headroom() {
        let mut clips = Vec::new();
        for cue in [Open, Move, Section, Confirm, Back, Close] {
            let data = cue.pcm();
            assert!(data.len() % 2 == 0 && (4800..67200).contains(&data.len()));
            assert!(!clips.contains(&data));
            clips.push(data);
            let samples: Vec<_> = data
                .chunks_exact(2)
                .map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs())
                .collect();
            assert!(samples[0] < 15 && *samples.last().unwrap() < 15);
            assert!(samples[..960].iter().any(|&v| v > 150));
            assert!((2500..14000).contains(samples.iter().max().unwrap()));
        }
    }
}
