//! Big Picture input. The window owns the timer and passes its current focus on each tick.
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::core::{s, w};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, ERROR_SUCCESS},
    System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
    UI::Input::XboxController::*,
};

mod guide;
mod playstation;
pub(crate) use guide::Guide;
use guide::{Press, GUIDE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    LB,
    RB,
    Start,
    Back,
    LT,
    RT,
}

use Button::*;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Guide(Guide),
    Button(Button),
}

impl Action {
    pub(crate) fn fresh(
        elapsed: Duration,
        guide: Option<Guide>,
        buttons: &[Button],
    ) -> Option<Self> {
        // Keep connection state after a slow read, but never replay old presses
        // or let two simultaneous buttons select and confirm in one sample.
        if elapsed >= Duration::from_millis(250) {
            return None;
        }
        match (guide, buttons) {
            (Some(guide), _) => Some(Self::Guide(guide)),
            (None, [button]) => Some(Self::Button(*button)),
            _ => None,
        }
    }
}

pub fn keyboard(key: &str) -> Option<Button> {
    Some(match key {
        "up" => Up,
        "down" => Down,
        "left" => Left,
        "right" => Right,
        "enter" | "space" => A,
        "escape" | "backspace" => B,
        "x" | "ч" => X,
        "y" | "н" => Y,
        "q" | "й" => LB,
        "e" | "у" => RB,
        "f10" => Start,
        "f1" => Back,
        "pageup" => LT,
        "pagedown" => RT,
        _ => return None,
    })
}

// The optional extended Windows 8+ entry point has one extra DWORD at
// the end. Allocate the full structure, including this reserved space.
#[derive(Default)]
#[repr(C)]
struct ExtendedState {
    state: XINPUT_STATE,
    reserved: u32,
}

enum XInput {
    Standard(unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32),
    Extended(unsafe extern "system" fn(u32, *mut ExtendedState) -> u32),
}

fn read(index: u32) -> Option<XINPUT_GAMEPAD> {
    static GET_STATE: OnceLock<Option<XInput>> = OnceLock::new();
    // Keep the successful module reference for the lifetime of the cached entry point.
    let api = GET_STATE
        .get_or_init(|| unsafe {
            for (dll, extended) in [(w!("xinput1_4.dll"), true), (w!("xinput9_1_0.dll"), false)] {
                let module =
                    LoadLibraryExW(dll, std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                if module.is_null() {
                    continue;
                }
                // Same optional XInputGetStateEx ordinal as SDL and Chromium.
                // Only probe the known system DLL. XInput 9.1.0 lacks this API.
                if extended {
                    if let Some(proc) = GetProcAddress(module, 100usize as *const u8) {
                        return Some(XInput::Extended(std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            unsafe extern "system" fn(u32, *mut ExtendedState) -> u32,
                        >(proc)));
                    }
                }
                if let Some(proc) = GetProcAddress(module, s!("XInputGetState")) {
                    // Both system DLLs export this exact XInputGetState signature.
                    return Some(XInput::Standard(std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32,
                    >(proc)));
                }
                FreeLibrary(module);
            }
            None
        })
        .as_ref()?;
    api.read(index)
}

impl XInput {
    fn read(&self, index: u32) -> Option<XINPUT_GAMEPAD> {
        let mut state = ExtendedState::default();
        let result = match self {
            Self::Extended(get_state) => unsafe { get_state(index, &mut state) },
            Self::Standard(get_state) => {
                let result = unsafe { get_state(index, &mut state.state) };
                // The public ABI reserves 0x0400, so its value is undefined.
                state.state.Gamepad.wButtons &= !GUIDE;
                result
            }
        };
        (result == ERROR_SUCCESS).then_some(state.state.Gamepad)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct InputContext {
    focused: bool,
    allow_guide: bool,
    game: Option<u64>,
}

impl InputContext {
    fn window(focused: bool, allow_guide: bool) -> Self {
        Self {
            focused,
            allow_guide,
            game: None,
        }
    }

    fn game(stamp: u64) -> Self {
        Self {
            focused: false,
            allow_guide: true,
            game: Some(stamp),
        }
    }
}

#[derive(Default)]
pub struct Poller {
    slots: [Option<Pad>; XUSER_MAX_COUNT as usize],
    scan_after: Option<Instant>,
    sony: playstation::Reader,
    playstation: bool,
    recent: [Option<(Instant, bool)>; RT as usize + 1],
    tuning: Tuning,
    context: InputContext,
    guide: Option<Guide>,
    guide_latched: bool,
    last_guide: Option<Instant>,
}

impl Poller {
    /// State of the last sample, including both native and mapped controllers.
    pub(crate) fn held(&self, key: Button) -> bool {
        self.context.focused
            && (self.sony.held(key) || self.slots.iter().flatten().any(|pad| pad.held(key)))
    }

    pub fn connected(&self) -> bool {
        self.sony.connected() || self.slots.iter().any(Option::is_some)
    }

    pub fn playstation(&self) -> bool {
        self.playstation
    }

    /// 0 is standard, 1 is less sensitive/slower, 2 is more sensitive/faster.
    pub fn configure(&mut self, dead_zone: u8, repeat: u8) {
        self.tuning = Tuning { dead_zone, repeat };
    }

    pub fn poll(&mut self, focused: bool) -> Vec<Button> {
        self.poll_context(focused, focused)
    }

    /// Only the context owner opts into Guide while DASH is in the background.
    /// Normal navigation always requires focus. No input is captured or injected.
    pub(crate) fn poll_context(&mut self, focused: bool, allow_guide: bool) -> Vec<Button> {
        self.poll_input(InputContext::window(focused, allow_guide))
    }

    pub(crate) fn poll_game(&mut self, stamp: u64) -> Vec<Button> {
        self.poll_input(InputContext::game(stamp))
    }

    fn poll_input(&mut self, context: InputContext) -> Vec<Button> {
        if cfg!(test) {
            return self.sample_input(context, Instant::now(), |_| None);
        }
        if context.focused || context.allow_guide {
            self.sony.start();
        }
        self.sample_input(context, Instant::now(), read)
    }

    // The overlay owns a separate reader while it has focus. Release ours
    // once, including while waiting for a game window to appear.
    pub(crate) fn suspend(&mut self) {
        if self.context != InputContext::default() {
            *self = Self {
                playstation: self.playstation,
                tuning: self.tuning,
                ..Self::default()
            };
        }
    }

    /// Read once after polling. Unhandled gestures expire on the next sample.
    pub(crate) fn take_guide(&mut self) -> Option<Guide> {
        self.guide.take()
    }

    #[cfg(test)]
    fn sample(
        &mut self,
        focused: bool,
        now: Instant,
        read: impl FnMut(u32) -> Option<XINPUT_GAMEPAD>,
    ) -> Vec<Button> {
        self.sample_context(focused, focused, now, read)
    }

    #[cfg(test)]
    fn sample_context(
        &mut self,
        focused: bool,
        allow_guide: bool,
        now: Instant,
        read: impl FnMut(u32) -> Option<XINPUT_GAMEPAD>,
    ) -> Vec<Button> {
        self.sample_input(InputContext::window(focused, allow_guide), now, read)
    }

    fn sample_input(
        &mut self,
        context: InputContext,
        now: Instant,
        mut read: impl FnMut(u32) -> Option<XINPUT_GAMEPAD>,
    ) -> Vec<Button> {
        let InputContext {
            focused,
            allow_guide,
            ..
        } = context;
        let mut events = Vec::new();
        self.guide = None;
        if !focused && !allow_guide {
            self.suspend();
            return events;
        }
        let rebase = self.context != context;
        if rebase {
            self.context = context;
            self.sony.rebase();
            self.recent = Default::default();
            // A re-focused window can see a held PS button before the
            // same press reaches its virtual XInput counterpart.
            self.guide_latched = true;
        }
        // A foreground game needs Guide gestures only. Focus changes rebase
        // both readers above, so no navigation history is needed in this mode.
        let navigation = focused.then_some(self.tuning);
        let sony_guide = self.sony.sample(now, navigation, allow_guide, &mut events);
        let mut xbox_guide = None;
        let native = events.len();
        // Empty XInput slots can be slow. Only query connected pads every frame.
        let scan = self.scan_after.is_none_or(|t| now >= t);
        if scan {
            self.scan_after = Some(now + Duration::from_secs(1));
        }
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if !scan && slot.is_none() {
                continue;
            }
            let Some(state) = read(index as u32) else {
                *slot = None;
                continue;
            };
            // Rebase known devices without restarting discovery of empty slots.
            if rebase {
                *slot = None;
            }
            let event = Pad::sample(slot, state, now, navigation, allow_guide, &mut events);
            xbox_guide = xbox_guide.or(event);
        }
        if focused {
            self.merge(now, native, &mut events);
        }
        // A virtual XInput mapping of a physical PS pad can be a frame
        // behind. Wait for both views to release before accepting another edge.
        if let Some(guide) = sony_guide.or(xbox_guide) {
            if !self.guide_latched
                && self
                    .last_guide
                    .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(65))
            {
                self.guide = Some(guide);
                self.last_guide = Some(now);
                self.playstation = sony_guide.is_some();
            }
            self.guide_latched = true;
        }
        if self.guide_latched
            && !self.sony.guide_held()
            && !self.slots.iter().flatten().any(|pad| pad.guide.down())
        {
            self.guide_latched = false;
        }
        events
    }

    fn merge(&mut self, now: Instant, native: usize, events: &mut Vec<Button>) {
        let sony = self.sony.connected();
        if sony != self.slots.iter().any(Option::is_some) {
            self.playstation = sony;
        }
        // Steam Input or DS4Windows may expose a second, slightly delayed Xbox
        // view of the same button. Prefer the native prompt in either order.
        let mut index = 0;
        events.retain(|&key| {
            let physical = index < native;
            index += 1;
            let last = &mut self.recent[key as usize];
            let echo = last.is_some_and(|(at, source)| {
                source != physical && now.saturating_duration_since(at) < Duration::from_millis(50)
            });
            if !physical && self.sony.held(key) {
                return false;
            }
            if physical || !echo {
                self.playstation = physical;
                *last = Some((now, physical));
            }
            !echo
        });
    }
}

#[derive(Clone, Copy, Default)]
struct Tuning {
    dead_zone: u8,
    repeat: u8,
}

impl Tuning {
    fn threshold(self) -> i32 {
        match self.dead_zone {
            1 => 21_000,
            2 => 11_500,
            _ => 16_000,
        }
    }

    fn delay(self, first: bool) -> Duration {
        let (initial, interval) = match self.repeat {
            1 => (460, 160),
            2 => (280, 65),
            _ => (360, 100),
        };
        Duration::from_millis(if first { initial } else { interval })
    }
}

const DIGITAL: [(Button, u16); 8] = [
    (A, XINPUT_GAMEPAD_A),
    (B, XINPUT_GAMEPAD_B),
    (X, XINPUT_GAMEPAD_X),
    (Y, XINPUT_GAMEPAD_Y),
    (LB, XINPUT_GAMEPAD_LEFT_SHOULDER),
    (RB, XINPUT_GAMEPAD_RIGHT_SHOULDER),
    (Start, XINPUT_GAMEPAD_START),
    (Back, XINPUT_GAMEPAD_BACK),
];

#[derive(Default)]
struct Pad {
    buttons: u16,
    guide: Press,
    debounce: [Option<Instant>; DIGITAL.len()],
    direction: Hold,
    triggers: [Hold; 2],
}

impl Pad {
    fn held(&self, key: Button) -> bool {
        self.direction.key == Some(key)
            || self.triggers.iter().any(|hold| hold.key == Some(key))
            || DIGITAL
                .iter()
                .any(|&(k, mask)| key == k && self.buttons & mask != 0)
    }

    fn sample(
        slot: &mut Option<Self>,
        mut raw: XINPUT_GAMEPAD,
        now: Instant,
        navigation: Option<Tuning>,
        allow_guide: bool,
        out: &mut Vec<Button>,
    ) -> Option<Guide> {
        let first = slot.is_none();
        let pad = slot.get_or_insert_with(Self::default);
        let event = if allow_guide {
            pad.guide.update(&mut raw.wButtons, now, first)
        } else {
            None
        };
        if let Some(tuning) = navigation {
            pad.update(raw, now, first, tuning, out);
        }
        event
    }

    fn update(
        &mut self,
        raw: XINPUT_GAMEPAD,
        now: Instant,
        first: bool,
        tuning: Tuning,
        out: &mut Vec<Button>,
    ) {
        let pressed = raw.wButtons & !self.buttons;
        self.buttons = raw.wButtons;
        for ((key, mask), due) in DIGITAL.into_iter().zip(&mut self.debounce) {
            if !first && pressed & mask != 0 && due.is_none_or(|t| now >= t) {
                out.push(key);
                *due = Some(now + Duration::from_millis(65));
            }
        }
        let next = direction(raw, self.direction.key, tuning);
        out.extend(self.direction.update(next, now, first, tuning));
        let triggers = [(LT, raw.bLeftTrigger), (RT, raw.bRightTrigger)];
        for ((key, pressure), hold) in triggers.into_iter().zip(&mut self.triggers) {
            let threshold = if hold.key.is_some() { 40 } else { 96 };
            out.extend(hold.update((pressure >= threshold).then_some(key), now, first, tuning));
        }
    }
}

// Pick one axis across both sticks. Favor the current direction near diagonals
// and release 5,500 units below the configured activation threshold.
fn direction(raw: XINPUT_GAMEPAD, current: Option<Button>, tuning: Tuning) -> Option<Button> {
    let (lx, ly) = (i32::from(raw.sThumbLX), i32::from(raw.sThumbLY));
    let (rx, ry) = (i32::from(raw.sThumbRX), i32::from(raw.sThumbRY));
    [
        (Up, XINPUT_GAMEPAD_DPAD_UP, ly.max(ry)),
        (Down, XINPUT_GAMEPAD_DPAD_DOWN, (-ly).max(-ry)),
        (Left, XINPUT_GAMEPAD_DPAD_LEFT, (-lx).max(-rx)),
        (Right, XINPUT_GAMEPAD_DPAD_RIGHT, lx.max(rx)),
    ]
    .into_iter()
    .map(|(key, mask, axis)| {
        let strength = if raw.wButtons & mask != 0 {
            65_536
        } else {
            axis
        };
        (key, strength + if current == Some(key) { 5_500 } else { 0 })
    })
    .max_by_key(|&(_, strength)| strength)
    .filter(|&(_, strength)| strength >= tuning.threshold())
    .map(|(key, _)| key)
}

#[derive(Default)]
struct Hold {
    key: Option<Button>,
    repeat_at: Option<Instant>,
}

impl Hold {
    fn update(
        &mut self,
        next: Option<Button>,
        now: Instant,
        first: bool,
        tuning: Tuning,
    ) -> Option<Button> {
        let previous = std::mem::replace(&mut self.key, next);
        let key = next.filter(|_| !first)?;
        let changed = previous != next;
        if !changed && self.repeat_at.is_none_or(|t| now < t) {
            return None;
        }
        // Schedule from now, so a delayed frame never replays missed repeats.
        self.repeat_at = Some(now + tuning.delay(changed));
        Some(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick(pad: &mut Poller, now: Instant, state: XINPUT_GAMEPAD) -> Vec<Button> {
        pad.sample(true, now, |slot| (slot == 3).then_some(state))
    }

    #[test]
    fn tray_controller_direct_switch_rebases_without_rescanning() {
        let mut input = Poller::default();
        let start = Instant::now();
        let window = InputContext::window(true, true);
        let first = InputContext::game(10);
        let second = InputContext::game(11);
        let chord = XINPUT_GAMEPAD_RIGHT_THUMB | XINPUT_GAMEPAD_BACK;
        for (ms, target, buttons, expected) in [
            (0, window, 0, None),
            (16, window, GUIDE, None),
            (32, first, GUIDE, None),
            (800, first, 0, None),
            (820, first, GUIDE, None),
            (840, second, GUIDE, None),
            (880, second, 0, None),
            (900, second, GUIDE, None),
            (940, second, 0, Some(Guide::Short)),
            (950, second, chord, None),
            (960, window, chord, None),
            (980, window, 0, None),
        ] {
            let mut reads = [0; 4];
            let now = start + Duration::from_millis(ms);
            let events = input.sample_input(target, now, |id| {
                reads[id as usize] += 1;
                (id == 1).then_some(XINPUT_GAMEPAD {
                    wButtons: buttons,
                    ..Default::default()
                })
            });
            assert_eq!(reads, if ms == 0 { [1; 4] } else { [0, 1, 0, 0] });
            assert!(events.is_empty());
            assert_eq!(input.take_guide(), expected);
            assert_eq!(input.take_guide(), None);
        }
    }

    #[test]
    fn guide_only_xinput_skips_navigation_and_rebases_focus() {
        let mut input = Poller::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let held = XINPUT_GAMEPAD {
            wButtons: XINPUT_GAMEPAD_A,
            sThumbLX: i16::MAX,
            bLeftTrigger: 255,
            ..Default::default()
        };
        let r3 = XINPUT_GAMEPAD_RIGHT_THUMB;
        for (ms, buttons, expected) in [
            (0, 0, None),
            (16, r3, None),
            (32, r3 | XINPUT_GAMEPAD_BACK, None),
            (96, r3, Some(Guide::Short)),
            (200, GUIDE, None),
            (950, GUIDE, Some(Guide::Long)),
        ] {
            let mut raw = held;
            raw.wButtons |= buttons;
            let events = input.sample_context(false, true, at(ms), |id| (id == 3).then_some(raw));
            assert_eq!(events.capacity(), 0);
            assert_eq!(input.take_guide(), expected);
            let pad = input.slots[3].as_ref().unwrap();
            assert!(!pad.held(A) && !pad.held(Right) && !pad.held(LT));
        }

        // A held control on return establishes a baseline, never an action.
        for ms in [1_000, 1_800] {
            assert!(tick(&mut input, at(ms), held).is_empty());
            assert_eq!(input.take_guide(), None);
        }
        assert!(tick(&mut input, at(1_820), XINPUT_GAMEPAD::default()).is_empty());
        assert_eq!(tick(&mut input, at(1_840), held), [A, Right, LT]);
    }

    #[test]
    fn holding_left_keeps_a_single_consent_edge_across_repeats() {
        let mut pad = Poller::default();
        let mut state = XINPUT_GAMEPAD::default();
        let now = Instant::now();
        let mut press = |ms, buttons| {
            let held = pad.held(Left);
            state.wButtons = buttons;
            !tick(&mut pad, now + Duration::from_millis(ms), state).is_empty() && !held
        };
        assert!(!press(0, 0));
        assert!(press(16, XINPUT_GAMEPAD_DPAD_LEFT));
        assert!(!press(600, XINPUT_GAMEPAD_DPAD_LEFT));
        assert!(!press(650, 0));
        assert!(press(700, XINPUT_GAMEPAD_DPAD_LEFT));
    }

    #[test]
    fn digital_edges_are_independent_and_never_repeat() {
        let mut pad = Poller::default();
        let mut state = XINPUT_GAMEPAD::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(tick(&mut pad, at(0), state).is_empty());
        state.wButtons = XINPUT_GAMEPAD_A;
        assert_eq!(tick(&mut pad, at(16), state), [A]);
        state.wButtons = 0;
        assert!(tick(&mut pad, at(32), state).is_empty());
        state.wButtons = XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_B;
        assert_eq!(tick(&mut pad, at(48), state), [B]);
        assert!(tick(&mut pad, at(500), state).is_empty());
        state.wButtons = 0;
        assert!(tick(&mut pad, at(520), state).is_empty());
        state.wButtons = XINPUT_GAMEPAD_A;
        assert_eq!(tick(&mut pad, at(540), state), [A]);
        assert_eq!(keyboard("enter"), Some(A));
        assert_eq!(keyboard("escape"), Some(B));
        assert_eq!(keyboard("f11"), None);
    }

    #[test]
    fn dpad_overrides_sticks_and_diagonal_jitter_does_not_skip_tiles() {
        let direction = |raw, current| super::direction(raw, current, Tuning::default());
        let mut raw = XINPUT_GAMEPAD {
            sThumbLX: 15_000,
            ..Default::default()
        };
        assert_eq!(direction(raw, None), None);
        raw.sThumbLX = 20_000;
        assert_eq!(direction(raw, None), Some(Right));
        raw.sThumbLY = 22_000;
        assert_eq!(direction(raw, Some(Right)), Some(Right));
        raw.sThumbLX = 12_000;
        assert_eq!(direction(raw, Some(Right)), Some(Up));
        raw.sThumbLY = 0;
        assert_eq!(direction(raw, Some(Right)), Some(Right));
        raw.sThumbLX = 9_000;
        assert_eq!(direction(raw, Some(Right)), None);
        raw.sThumbRY = i16::MIN;
        assert_eq!(direction(raw, None), Some(Down));
        raw.wButtons = XINPUT_GAMEPAD_DPAD_LEFT;
        assert_eq!(direction(raw, Some(Down)), Some(Left));
    }

    #[test]
    fn stick_threshold_and_repeat_presets_apply_to_both_axes_and_triggers() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        for (setting, threshold, delay, interval) in [
            (0, 16_000, 360, 100),
            (1, 21_000, 460, 160),
            (2, 11_500, 280, 65),
            (255, 16_000, 360, 100),
        ] {
            let mut pad = Poller::default();
            pad.configure(setting, setting);
            let mut raw = XINPUT_GAMEPAD::default();
            assert!(tick(&mut pad, at(0), raw).is_empty());
            raw.sThumbRY = threshold - 1;
            assert!(tick(&mut pad, at(1), raw).is_empty());
            raw.sThumbRY = threshold;
            raw.bRightTrigger = 180;
            assert_eq!(tick(&mut pad, at(2), raw), [Up, RT]);
            pad.configure(setting, setting);
            assert!(tick(&mut pad, at(delay + 1), raw).is_empty());
            assert_eq!(tick(&mut pad, at(delay + 2), raw), [Up, RT]);
            assert!(tick(&mut pad, at(delay + interval + 1), raw).is_empty());
            assert_eq!(tick(&mut pad, at(delay + interval + 2), raw), [Up, RT]);
            raw.bRightTrigger = 0;
            raw.sThumbRY = 0;
            raw.sThumbLX = -threshold;
            assert_eq!(tick(&mut pad, at(delay + interval + 20), raw), [Left]);
        }
    }

    #[test]
    fn held_navigation_repeats_once_per_deadline_even_after_a_stall() {
        let mut pad = Poller::default();
        let mut state = XINPUT_GAMEPAD::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(tick(&mut pad, at(0), state).is_empty());
        state.wButtons = XINPUT_GAMEPAD_DPAD_UP;
        state.bRightTrigger = 100;
        assert_eq!(tick(&mut pad, at(20), state), [Up, RT]);
        state.bRightTrigger = 75;
        assert!(tick(&mut pad, at(375), state).is_empty());
        assert_eq!(tick(&mut pad, at(380), state), [Up, RT]);
        assert_eq!(tick(&mut pad, at(480), state), [Up, RT]);
        state.bRightTrigger = 30;
        assert_eq!(tick(&mut pad, at(2_000), state), [Up]);
        state.bRightTrigger = 75;
        assert!(tick(&mut pad, at(2_016), state).is_empty());
        state.bLeftTrigger = 255;
        assert_eq!(tick(&mut pad, at(2_032), state), [LT]);
    }

    #[test]
    fn blur_disconnect_and_reconnect_suppress_existing_presses() {
        let mut pad = Poller::default();
        let mut now = Instant::now();
        let state = XINPUT_GAMEPAD {
            wButtons: XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_DPAD_UP,
            bLeftTrigger: 255,
            ..Default::default()
        };
        assert!(tick(&mut pad, now, XINPUT_GAMEPAD::default()).is_empty());
        assert!(pad.connected());
        assert_eq!(tick(&mut pad, now, state), [A, Up, LT]);
        assert!(pad
            .sample(false, now, |_| panic!("polled while inactive"))
            .is_empty());
        assert!(!pad.connected());
        assert!(tick(&mut pad, now, state).is_empty());
        now += Duration::from_secs(2);
        assert!(tick(&mut pad, now, state).is_empty());
        assert!(pad
            .sample(true, now, |slot| {
                assert_eq!(slot, 3);
                None
            })
            .is_empty());
        assert!(!pad.connected());
        assert!(pad.sample(true, now, |_| panic!("busy rescan")).is_empty());
        now += Duration::from_secs(1);
        assert!(tick(&mut pad, now, state).is_empty());
        assert!(pad.connected());
        assert!(tick(&mut pad, now, XINPUT_GAMEPAD::default()).is_empty());
        assert_eq!(tick(&mut pad, now, state), [A, Up, LT]);
    }

    #[test]
    fn four_pads_keep_independent_press_history() {
        let mut pad = Poller::default();
        let now = Instant::now();
        let mut states = [Some(XINPUT_GAMEPAD::default()); 4];
        let mut sample = |states: [Option<XINPUT_GAMEPAD>; 4]| {
            pad.sample(true, now, |slot| states[slot as usize])
        };
        assert!(sample(states).is_empty());
        for i in 0..4 {
            states[i].as_mut().unwrap().wButtons = XINPUT_GAMEPAD_A;
            assert_eq!(sample(states), [A]);
        }
        states[0] = None;
        assert!(sample(states).is_empty());
        assert!(pad.connected());
    }
}
