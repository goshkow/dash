//! Follow a direct launch across a short gap between a publisher's
//! verified bootstrapper and the actual game. Never inspect auth arguments.
use crate::model::Target;
use std::path::Path;
use std::time::Duration;

const NORMAL_GAP: Duration = Duration::from_secs(4);
const BOOTSTRAP_GAP: Duration = Duration::from_secs(30);

pub(super) fn is_loader(exe: &Path) -> bool {
    let Some(stem) = exe.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let stem = stem.to_ascii_lowercase();
    [
        "bootstrapper",
        "launcher",
        "start_protected_game",
        "_eac",
        "_eac_eos",
        "_be",
        "_battleye",
        "belauncher",
        "_eos",
        "prelauncher",
        "playgtav",
        "redprelauncher",
    ]
    .iter()
    .any(|suffix| stem.ends_with(suffix))
}

pub(super) struct Monitor {
    loader: bool,
    first_exit: Option<Duration>,
}

impl Monitor {
    pub(super) fn for_source(target: &Target, dir: &Path, epic_loader: bool) -> Option<Self> {
        match target {
            Target::Epic(_) => Some(Self::new(epic_loader)),
            Target::File(path) if crate::overlay::is_dedicated_game_dir(dir) => {
                Some(Self::new(is_loader(path)))
            }
            // Never attribute another program in Downloads to this shortcut.
            _ => None,
        }
    }

    fn new(loader: bool) -> Self {
        Self {
            loader,
            first_exit: None,
        }
    }

    // Only called after the original process leaves. A second short-lived
    // helper must not restart the entire grace period on every poll.
    pub(super) fn waiting(
        &mut self,
        success: bool,
        successor: bool,
        age: Duration,
        absent: Duration,
    ) -> bool {
        let exit = *self.first_exit.get_or_insert(age);
        // A successor may itself be another helper (e.g. anti-cheat).
        // Even a long-lived one can leave a short final gap before the game.
        if successor || !success {
            return false;
        }
        absent < NORMAL_GAP || (self.loader && age.saturating_sub(exit) < BOOTSTRAP_GAP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_battleye_and_common_epic_bootstrappers() {
        for exe in [
            "FortniteClient-Win64-Shipping_BE.exe",
            "BELauncher.exe",
            "Game_BattlEye.exe",
            "Start_Protected_Game.exe",
            "PlayGTAV.exe",
            "REDprelauncher.exe",
        ] {
            assert!(is_loader(Path::new(exe)), "{exe}");
        }
        assert!(!is_loader(Path::new("FortniteClient-Win64-Shipping.exe")));
    }
    use Duration as D;

    #[test]
    fn local_loaders_follow_only_their_own_installation() {
        let local = |dir: &str| {
            let folder = Path::new(dir);
            Monitor::for_source(
                &Target::File(folder.join("GameLauncher.exe")),
                folder,
                false,
            )
        };
        assert!(local(r"C:\Users\Player\Downloads").is_none());
        let mut dedicated = local(r"C:\Games\Sample").unwrap();
        assert!(dedicated.waiting(true, false, D::from_secs(1), D::from_secs(1)));
        assert!(dedicated.waiting(true, false, D::from_secs(6), D::from_secs(6)));
        assert!(!dedicated.waiting(true, true, D::from_secs(7), D::ZERO));
        assert!(
            Monitor::for_source(&Target::Steam(42), Path::new(r"C:\Games\Test"), true).is_none()
        );
    }

    #[test]
    fn only_a_loader_filename_can_extend_the_wait() {
        for name in [
            "GameBootstrapper.exe",
            "GAMElauncher.EXE",
            "start_protected_game.exe",
            "bin/Shipping_EAC_EOS.exe",
        ] {
            assert!(is_loader(Path::new(name)));
        }
        assert!(!is_loader(Path::new("launcher/Game.exe")));
        let mut game = Monitor::new(false);
        assert!(game.waiting(true, false, D::from_secs(2), D::from_secs(2)));
        assert!(!game.waiting(true, false, D::from_secs(4), D::from_secs(4)));
        assert!(!Monitor::new(true).waiting(false, false, D::from_secs(1), D::from_secs(1)));
    }

    #[test]
    fn a_slow_anti_cheat_handoff_survives_a_helper_then_returns_promptly() {
        let mut monitor = Monitor::new(true);
        let mut poll =
            |t, active, gap| monitor.waiting(true, active, D::from_secs(t), D::from_secs(gap));
        assert!(poll(14, false, 1));
        assert!(poll(22, false, 9));
        assert!(!poll(23, true, 0));
        assert!(poll(30, false, 7));
        assert!(!poll(31, true, 0));
        assert!(!poll(40, true, 0));
        assert!(poll(41, false, 1));
        assert!(!poll(42, true, 0));
        assert!(poll(43, false, 1));
        assert!(!poll(46, false, 4));
    }

    #[test]
    fn failed_handoff_has_one_deadline_even_with_multiple_helpers() {
        let mut monitor = Monitor::new(true);
        let mut poll =
            |t, active, gap| monitor.waiting(true, active, D::from_secs(t), D::from_secs(gap));
        assert!(poll(1, false, 1));
        assert!(!poll(12, true, 0));
        assert!(poll(20, false, 8));
        assert!(!poll(31, false, 19));
    }
}
