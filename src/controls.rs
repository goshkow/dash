//! Controller preferences live in the active DASH profile. Button events stay
//! logical so changing the printed symbols cannot remap a confirmation action.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hints {
    Keyboard,
    Xbox,
    PlayStation,
}

#[derive(Default, Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Symbols {
    Xbox,
    PlayStation,
    #[default]
    #[serde(other)]
    Auto,
}

#[derive(Default, Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Low,
    High,
    #[default]
    #[serde(other)]
    Standard,
}

impl Level {
    fn value(self) -> u8 {
        match self {
            Self::Low => 1,
            Self::Standard => 0,
            Self::High => 2,
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub symbols: Symbols,
    pub sensitivity: Level,
    pub repeat: Level,
}

#[derive(Clone, Copy)]
pub enum Change {
    Symbols(Symbols),
    Sensitivity(Level),
    Repeat(Level),
    Reset,
}

impl Settings {
    pub fn apply(&mut self, change: Change) {
        match change {
            Change::Symbols(value) => self.symbols = value,
            Change::Sensitivity(value) => self.sensitivity = value,
            Change::Repeat(value) => self.repeat = value,
            Change::Reset => *self = Self::default(),
        }
    }

    pub fn configure(self, input: &mut crate::gamepad::Poller) {
        input.configure(self.sensitivity.value(), self.repeat.value());
    }

    pub fn hints(self, keyboard: bool, playstation: bool) -> Hints {
        match (keyboard, self.symbols) {
            (true, _) => Hints::Keyboard,
            (_, Symbols::PlayStation) => Hints::PlayStation,
            (_, Symbols::Auto) if playstation => Hints::PlayStation,
            _ => Hints::Xbox,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Prefs;

    #[test]
    fn auto_follows_input_and_symbol_override_never_replaces_keyboard() {
        let mut settings = Settings::default();
        assert_eq!(settings.hints(false, false), Hints::Xbox);
        assert_eq!(settings.hints(false, true), Hints::PlayStation);
        settings.apply(Change::Symbols(Symbols::PlayStation));
        assert_eq!(settings.hints(false, false), Hints::PlayStation);
        settings.apply(Change::Symbols(Symbols::Xbox));
        assert_eq!(settings.hints(false, true), Hints::Xbox);
        assert_eq!(settings.hints(true, true), Hints::Keyboard);
    }

    #[test]
    fn controls_survive_round_trip_and_unknown_settings_do_not_reset_the_profile() {
        let mut p: Prefs = serde_json::from_str(
            r#"{"download_mbps":18,"controls":{"symbols":"unknown","repeat":"unknown"}}"#,
        )
        .unwrap();
        assert_eq!(p.controls, Settings::default());
        p.controls.apply(Change::Repeat(Level::High));
        p.controls.apply(Change::Sensitivity(Level::Low));
        p.controls.apply(Change::Symbols(Symbols::PlayStation));
        let mut loaded: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(loaded.controls, p.controls);
        assert_eq!(loaded.controls.repeat.value(), 2);
        assert_eq!(loaded.controls.sensitivity.value(), 1);
        loaded.controls.apply(Change::Reset);
        assert_eq!(loaded.controls, Settings::default());
        assert_eq!(loaded.download_mbps, 18);
    }
}
