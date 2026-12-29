//! Short local effects only. A call owns its current pulse, never a window
//! rendering a copy of the banner. Repetition requires a fresh state check.
use super::{Duration, Instant, Launcher, Peer};
use crate::couch::SoundDevice;
use std::sync::{mpsc, OnceLock};
use wv_windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cue {
    Message,
    Incoming,
    Outgoing,
    Failed,
}

impl Cue {
    fn pcm(self) -> &'static [u8] {
        static CLIPS: [OnceLock<Vec<u8>>; 4] = [const { OnceLock::new() }; 4];
        CLIPS[self as usize].get_or_init(|| {
            // Rounded, non-musical pulses. A double trill for the recipient,
            // a low sustained ringback for the caller and a falling error cue.
            let (ms, hz, sweep, decay, repeat) = match self {
                Self::Message => (155, 635., 360., 3., false),
                Self::Incoming => (245, 705., 120., 1.8, true),
                Self::Outgoing => (555, 422., 0., 0.6, false),
                Self::Failed => (275, 395., -206., 1.4, false),
            };
            let frames = ms * 48;
            let mut data = Vec::with_capacity(frames * 2);
            for i in 0..frames {
                let t = i as f32 / 48_000.;
                let x = i as f32 / frames as f32;
                let phase = std::f32::consts::TAU * t * (hz + 0.5 * sweep * x);
                let fade = (t * 64.).min(1.) * ((1. - x) * 4.).min(1.) * (-decay * x).exp();
                let pulse = phase.sin() + 0.18 * (phase * 2.03).sin();
                data.extend_from_slice(&((pulse * fade * 9_000.) as i16).to_le_bytes());
            }
            if repeat {
                data.resize(data.len() + 65 * 96, 0);
                data.extend_from_within(..frames * 2);
            }
            data
        })
    }
}

struct Event {
    cue: Cue,
    level: u8,
    sent: Instant,
    stop: Option<mpsc::Receiver<()>>,
}

impl Event {
    fn play(cue: Cue, level: u8, stop: Option<mpsc::Receiver<()>>) {
        if level == 0 || cfg!(any(test, feature = "previews")) {
            return;
        }
        static PIPE: OnceLock<Option<mpsc::SyncSender<Event>>> = OnceLock::new();
        if let Some(tx) = PIPE.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel(4);
            std::thread::Builder::new()
                .name("dash-chat-audio".into())
                .spawn(move || worker(rx))
                .ok()
                .map(|_| tx)
        }) {
            let _ = tx.try_send(Self {
                cue,
                level,
                sent: Instant::now(),
                stop,
            });
        }
    }
}

fn worker(rx: mpsc::Receiver<Event>) {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    let mut device = None;
    loop {
        let event = if device.is_some() {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(e) => e,
                Err(_) => {
                    device = None;
                    continue;
                }
            }
        } else {
            let Ok(e) = rx.recv() else { break };
            e
        };
        let data = event.cue.pcm();
        if device.is_none() {
            device = SoundDevice::open();
        }
        // Opening an endpoint may take longer than the user needs to answer.
        if event.sent.elapsed() > Duration::from_millis(450)
            || event
                .stop
                .as_ref()
                .is_some_and(|s| matches!(s.try_recv(), Err(mpsc::TryRecvError::Disconnected)))
        {
            continue;
        }
        let gain = event.level.min(100) as f32 * 0.01;
        if !device
            .as_mut()
            .is_some_and(|d| d.play_pcm(data, gain).is_ok())
        {
            device = None;
        } else if let Some(stop) = event.stop {
            // Dropping the owner wakes the worker immediately, even midway
            // through a pulse. This private device never carries call audio.
            let tail = Duration::from_millis(data.len() as u64 / 96 + 80);
            if !matches!(
                stop.recv_timeout(tail),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                device = None;
            }
        }
    }
    drop(device);
    unsafe { CoUninitialize() };
}

#[derive(Default)]
pub(super) struct Ring {
    next: Option<Instant>,
    playing: Option<mpsc::Sender<()>>,
}

impl Ring {
    pub(super) fn incoming(&mut self, level: u8) {
        self.tick(Cue::Incoming, level, Instant::now());
    }

    pub(super) fn outgoing(&mut self, level: u8) {
        self.tick(Cue::Outgoing, level, Instant::now());
    }

    fn tick(&mut self, cue: Cue, level: u8, now: Instant) {
        if level == 0 {
            *self = Self::default();
        } else if self.next.is_none_or(|next| now >= next) {
            let gap = if cue == Cue::Incoming { 2450 } else { 3200 };
            self.next = Some(now + Duration::from_millis(gap));
            let (tx, rx) = mpsc::channel();
            self.playing = Some(tx);
            Event::play(cue, level, Some(rx));
        }
    }
}

fn level(prefs: &crate::library::Prefs, couch: bool, status: dash_cm::Status) -> u8 {
    if prefs.disable_chat_sounds || status == dash_cm::Status::Busy {
        0
    } else if couch {
        prefs.couch_volume()
    } else {
        40
    }
}

impl Launcher {
    fn chat_sound_level(&self) -> u8 {
        if self.demo || self.rt.loading {
            0
        } else {
            level(
                &self.rt.prefs,
                self.rt.couch.active,
                self.rt.accounts.steam_status(self.rt.user),
            )
        }
    }

    pub(super) fn call_sound_level(&self, peer: Peer) -> u8 {
        if self.chat_notifications_muted(peer.0, peer.1) {
            0
        } else {
            self.chat_sound_level()
        }
    }

    pub(super) fn chat_failure_sound(&self, peer: Peer) {
        Event::play(Cue::Failed, self.call_sound_level(peer), None);
    }

    // Both routes already validate the sender, mute, account and live unread
    // stamp. Keep a single arrival watermark when foreground windows change.
    pub(crate) fn chat_notification_sound(&mut self, received: Instant) {
        let level = self.chat_sound_level();
        let last = &mut self.rt.messenger.last_sound;
        if last.is_some_and(|t| received.saturating_duration_since(t) < Duration::from_secs(1)) {
            return;
        }
        *last = Some(received);
        Event::play(Cue::Message, level, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_are_distinct_short_and_fade_to_silence() {
        let mut clips = Vec::new();
        for cue in [Cue::Message, Cue::Incoming, Cue::Outgoing, Cue::Failed] {
            let data = cue.pcm();
            assert!(!clips.contains(&data));
            clips.push(data);
            assert_eq!(data.len() % 2, 0);
            assert!((96 * 100..96 * 600).contains(&data.len()));
            let samples: Vec<_> = data
                .chunks_exact(2)
                .map(|pair| i16::from_le_bytes([pair[0], pair[1]]).unsigned_abs())
                .collect();
            assert!(samples[0] == 0 && *samples.last().unwrap() < 5);
            assert!((4000..11000).contains(samples.iter().max().unwrap()));
        }
    }

    #[test]
    fn only_a_current_owner_can_repeat_or_finish_a_pulse() {
        let now = Instant::now();
        let mut ring = Ring::default();
        ring.tick(Cue::Incoming, 40, now);
        let next = ring.next.unwrap();
        let (tx, rx) = mpsc::channel();
        ring.playing = Some(tx);
        ring.tick(Cue::Incoming, 40, now + Duration::from_secs(2));
        assert_eq!(ring.next, Some(next));
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Empty));
        ring.tick(Cue::Incoming, 0, now + Duration::from_secs(2));
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert!(ring.next.is_none());
        ring.tick(Cue::Outgoing, 40, now);
        assert!(ring.next.unwrap() > next);
        let (tx, rx) = mpsc::channel();
        ring.playing = Some(tx);
        drop(ring);
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn dnd_and_the_profile_switch_override_the_menu_level() {
        use dash_cm::Status::{Busy, Online};
        let mut prefs = crate::library::Prefs::default();
        assert_eq!(level(&prefs, false, Online), 40);
        prefs.couch_volume_percent = Some(0);
        assert_eq!(level(&prefs, true, Online), 0);
        assert_eq!(level(&prefs, false, Online), 40);
        prefs.couch_volume_percent = Some(70);
        assert_eq!(level(&prefs, true, Online), 70);
        assert_eq!(level(&prefs, true, Busy), 0);
        assert_eq!(level(&prefs, false, Busy), 0);
        prefs.disable_chat_sounds = true;
        assert_eq!(level(&prefs, false, Online), 0);
        assert_eq!(level(&prefs, true, Online), 0);
    }
}
