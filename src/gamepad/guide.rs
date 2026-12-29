//! PS / Xbox Guide is independent of navigation. If Windows or a controller
//! driver reserves the centre button, hold R3 and press View (Share/Create).
//! Release for a tap, or hold both for 750 ms. Starting with View alone keeps
//! its normal action. This read-only shortcut never changes Xbox Game Bar.
use super::{Duration, Instant, XINPUT_GAMEPAD_BACK, XINPUT_GAMEPAD_RIGHT_THUMB};

pub(super) const GUIDE: u16 = 0x0400;
const LONG: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Guide {
    Short,
    Long,
}

#[derive(Default)]
pub(super) struct Press {
    down: bool,
    back: bool,
    chord: bool,
    since: Option<Instant>,
}

impl Press {
    pub(super) fn down(&self) -> bool {
        self.down
    }

    pub(super) fn update(&mut self, buttons: &mut u16, now: Instant, first: bool) -> Option<Guide> {
        let centre = *buttons & GUIDE != 0;
        let stick = *buttons & XINPUT_GAMEPAD_RIGHT_THUMB != 0;
        let back = *buttons & XINPUT_GAMEPAD_BACK != 0;
        let fresh = back && !self.back;
        self.back = back;
        self.chord = back && (self.chord || fresh && stick);
        if self.chord {
            // Releasing R3 before View must not leak a Back press to the UI.
            *buttons &= !XINPUT_GAMEPAD_BACK;
        }
        let down = centre || self.chord && stick;
        if !first && !self.down && down && (centre || fresh) {
            self.since = Some(now);
        }
        self.down = down;
        let duration = now.saturating_duration_since(self.since?);
        if duration >= LONG {
            self.since = None;
            Some(Guide::Long)
        } else if !down {
            self.since = None;
            Some(Guide::Short)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Button, ExtendedState, Poller, XInput, XINPUT_GAMEPAD, XINPUT_GAMEPAD_A, XINPUT_STATE,
    };
    use super::*;

    #[test]
    fn public_xinput_never_interprets_reserved_bits_as_guide() {
        unsafe extern "system" fn ordinary(_: u32, state: *mut XINPUT_STATE) -> u32 {
            unsafe { (*state).Gamepad.wButtons = GUIDE | XINPUT_GAMEPAD_A };
            0
        }
        unsafe extern "system" fn extended(index: u32, state: *mut ExtendedState) -> u32 {
            unsafe {
                (*state).reserved = u32::MAX;
                (*state).state.Gamepad.wButtons = GUIDE;
            }
            index
        }
        assert_eq!(
            XInput::Standard(ordinary).read(0).unwrap().wButtons,
            XINPUT_GAMEPAD_A
        );
        assert_eq!(XInput::Extended(extended).read(0).unwrap().wButtons, GUIDE);
        assert!(XInput::Extended(extended).read(1).is_none());
    }

    fn raw(buttons: u16) -> XINPUT_GAMEPAD {
        XINPUT_GAMEPAD {
            wButtons: buttons,
            ..Default::default()
        }
    }

    #[test]
    fn tap_and_hold_are_exclusive_and_never_repeat() {
        let mut input = Poller::default();
        let start = Instant::now();
        let mut tick = |ms, buttons| {
            let now = start + Duration::from_millis(ms);
            assert!(input
                .sample(true, now, |id| (id == 1).then(|| raw(buttons)))
                .is_empty());
            let event = input.take_guide();
            assert_eq!(input.take_guide(), None);
            event
        };
        assert_eq!(tick(0, 0), None);
        assert_eq!(tick(10, GUIDE), None);
        assert_eq!(tick(60, 0), Some(Guide::Short));
        assert_eq!(tick(70, 0), None);
        assert_eq!(tick(150, GUIDE), None);
        assert_eq!(tick(899, GUIDE), None);
        assert_eq!(tick(900, GUIDE), Some(Guide::Long));
        assert_eq!(tick(2_000, GUIDE), None);
        assert_eq!(tick(2_020, 0), None);
        assert_eq!(tick(2_100, GUIDE), None);
        assert_eq!(tick(2_860, 0), Some(Guide::Long));
    }

    #[test]
    fn only_a_fresh_press_in_the_same_context_and_slot_can_emit() {
        let mut input = Poller::default();
        let start = Instant::now();
        let mut tick = |ms, focused, enabled, buttons: Option<u16>| {
            let now = start + Duration::from_millis(ms);
            let events = input.sample_context(focused, enabled, now, |id| {
                if id == 0 {
                    buttons.map(raw)
                } else {
                    None
                }
            });
            assert!(events.is_empty());
            assert!(!input.held(Button::A));
            input.take_guide()
        };
        assert_eq!(tick(0, true, true, Some(GUIDE)), None);
        assert_eq!(tick(800, true, true, Some(0)), None);
        assert_eq!(tick(830, true, true, Some(GUIDE)), None);
        assert_eq!(tick(900, false, true, Some(GUIDE)), None);
        assert_eq!(tick(1_750, false, true, Some(0)), None);
        assert_eq!(
            tick(1_800, false, true, Some(GUIDE | XINPUT_GAMEPAD_A)),
            None
        );
        assert_eq!(tick(1_860, false, true, Some(0)), Some(Guide::Short));
        assert_eq!(tick(1_980, false, true, Some(GUIDE)), None);
        assert_eq!(tick(2_100, false, true, None), None);
        assert_eq!(tick(3_200, false, true, Some(GUIDE)), None);
        assert_eq!(tick(4_000, false, true, Some(0)), None);
        assert_eq!(tick(4_100, false, true, Some(GUIDE)), None);
        assert_eq!(tick(4_200, true, false, Some(GUIDE)), None);
        assert_eq!(tick(4_300, true, true, Some(GUIDE)), None);
        assert_eq!(tick(4_400, true, true, Some(0)), None);
    }

    #[test]
    fn fallback_does_not_steal_view_alone_or_mix_controllers() {
        let mut input = Poller::default();
        let start = Instant::now();
        let mut tick = |ms, one, two| {
            let now = start + Duration::from_millis(ms);
            let events = input.sample(true, now, |id| {
                [one, two].get(id as usize).copied().map(raw)
            });
            (events, input.take_guide())
        };
        let stick = XINPUT_GAMEPAD_RIGHT_THUMB;
        let view = XINPUT_GAMEPAD_BACK;
        assert_eq!(tick(0, 0, 0), (vec![], None));
        assert_eq!(tick(10, stick, view), (vec![Button::Back], None));
        assert_eq!(tick(20, stick, view | stick), (vec![], None));
        assert_eq!(tick(30, stick, 0), (vec![], None));
        assert_eq!(tick(70, stick | view, 0), (vec![], None));
        assert_eq!(tick(110, view, 0), (vec![], Some(Guide::Short)));
        assert_eq!(tick(130, view, 0), (vec![], None));
        assert_eq!(tick(150, 0, 0), (vec![], None));
        assert_eq!(tick(200, stick | view, 0), (vec![], None));
        assert_eq!(tick(950, stick | view, 0), (vec![], Some(Guide::Long)));
        assert_eq!(tick(960, stick, 0), (vec![], None));
        assert_eq!(tick(970, view, 0), (vec![Button::Back], None));
    }
}
