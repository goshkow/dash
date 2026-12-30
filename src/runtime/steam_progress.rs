use super::Runtime;
use crate::library::downloads::{bytes, fraction, percent};
use crate::native::{steam_client::ReadyState, steam_runtime::SetupProgress};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    License,
    Client(ReadyState),
}

impl Runtime {
    pub(super) fn update_setup_progress(&mut self, step: SetupProgress) -> bool {
        let (label, value) = match step {
            SetupProgress::Packages(n, total) => {
                (format!("Проверяем пакеты Steam · {n} из {total}"), None)
            }
            SetupProgress::Bytes(n, total) if n < total => {
                let ratio = fraction(n, total);
                (
                    format!(
                        "Данные модуля · {} из {} · {}",
                        bytes(n),
                        bytes(total),
                        percent(ratio)
                    ),
                    Some(ratio),
                )
            }
            SetupProgress::Bytes(..) => ("Проверяем целостность пакетов…".to_owned(), None),
            SetupProgress::Unpack(n, total) => (
                format!("Распаковка · пакет {} из {total}", n + 1),
                Some(fraction(n as u64, total as u64)),
            ),
            SetupProgress::Applying => ("Применяем изменения…".to_owned(), None),
        };
        if self.steam_setup_label == label && self.steam_setup_fraction == value {
            return false;
        }
        self.steam_setup_label = label;
        self.steam_setup_fraction = value;
        true
    }

    // An intent to play isn't an active game. Drop only the matching ticket
    // and never touch a launch which has already passed to the game client.
    pub(crate) fn cancel_license_checks(&mut self) {
        self.steam_progress.retain(|uid, (serial, stage)| {
            if *stage == Stage::License
                && self.pending.get(uid) == Some(serial)
                && !self.playing.contains(uid)
            {
                self.pending.remove(uid);
                self.starting.remove(uid);
                false
            } else {
                true
            }
        });
    }

    // A client poll can finish after cancellation or a second launch of the same game.
    pub(super) fn set_steam_progress(&mut self, uid: &str, serial: u64, stage: ReadyState) -> bool {
        if self.pending.get(uid) != Some(&serial) {
            return false;
        }
        if stage == ReadyState::Ready {
            return self.steam_progress.remove(uid).is_some();
        }
        let stage = Stage::Client(stage);
        if self.steam_progress.get(uid) == Some(&(serial, stage)) {
            return false;
        }
        self.steam_progress.insert(uid.to_owned(), (serial, stage));
        true
    }

    pub(crate) fn steam_launch_status(&self, uid: &str) -> Option<&'static str> {
        let &(serial, stage) = self.steam_progress.get(uid)?;
        if self.pending.get(uid) != Some(&serial) {
            return None;
        }
        match stage {
            Stage::License => Some("ПРОВЕРЯЕМ ЛИЦЕНЗИЮ"),
            Stage::Client(ReadyState::Waiting) => Some("Вход в Steam…"),
            Stage::Client(ReadyState::Updating) => Some("Обновление Steam…"),
            Stage::Client(ReadyState::LoadingLibrary) => Some("Подготовка библиотеки Steam…"),
            Stage::Client(ReadyState::Ready) => None,
        }
    }

    // Once the command leaves the UI it cannot be recalled. Keep its serial
    // through process detection, but stop offering cancellation atomically.
    pub(super) fn commit_steam_launch(&mut self, uid: &str, serial: u64) -> bool {
        if self.pending.get(uid) != Some(&serial) {
            return false;
        }
        self.pending.remove(uid);
        self.steam_progress
            .insert(uid.to_owned(), (serial, Stage::Client(ReadyState::Ready)));
        true
    }

    pub(super) fn owns_steam_handoff(&self, uid: &str, serial: u64) -> bool {
        !self.pending.contains_key(uid)
            && self.steam_progress.get(uid) == Some(&(serial, Stage::Client(ReadyState::Ready)))
    }

    pub(super) fn fail_steam_launch(&mut self, uid: &str, serial: u64) -> bool {
        if self.pending.get(uid) != Some(&serial) && !self.owns_steam_handoff(uid, serial) {
            return false;
        }
        self.pending.remove(uid);
        self.starting.remove(uid);
        self.end_launch(uid);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_setup_keeps_download_unpack_and_publication_distinct() {
        let mut rt = Runtime::default();
        for (stage, caption, fill) in [
            (SetupProgress::Packages(1, 5), "Проверяем пакеты", None),
            (
                SetupProgress::Bytes(2_000_000, 8_000_000),
                "2,0 МБ из 8,0 МБ · 25,0%",
                Some(0.25),
            ),
            (
                SetupProgress::Bytes(8_000_000, 8_000_000),
                "целостность",
                None,
            ),
            (SetupProgress::Unpack(1, 2), "пакет 2 из 2", Some(0.5)),
            (SetupProgress::Applying, "Применяем изменения", None),
        ] {
            assert!(rt.update_setup_progress(stage));
            assert!(rt.steam_setup_label.contains(caption));
            assert_eq!(rt.steam_setup_fraction, fill);
            assert!(!rt.update_setup_progress(stage));
        }
    }

    #[gpui::test]
    fn steam_waiting_uses_the_game_caption_and_preserves_a_dialog(cx: &mut gpui::TestAppContext) {
        use crate::{Launcher, Popup};
        use gpui::prelude::*;
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, _| {
            let uid = a.games[0].uid.clone();
            a.popup = Popup::Notice;
            a.rt.status = "unrelated".to_owned();
            a.rt.starting.insert(uid.clone());
            a.rt.pending.insert(uid.clone(), 15);
            for (stage, caption) in [
                (ReadyState::Updating, "Обновление Steam…"),
                (ReadyState::Waiting, "Вход в Steam…"),
                (ReadyState::LoadingLibrary, "Подготовка библиотеки Steam…"),
                (ReadyState::Ready, "ИГРА ЗАПУСКАЕТСЯ"),
            ] {
                assert!(a.rt.set_steam_progress(&uid, 15, stage));
                assert_eq!(a.hero_status(&a.games[0]), caption);
                assert!(a.popup == Popup::Notice && a.rt.status == "unrelated");
            }
        });
    }

    #[test]
    fn account_switch_only_cancels_the_matching_license_wait() {
        let mut rt = Runtime::default();
        for (uid, serial) in [("waiting", 4), ("client", 5), ("replaced", 6)] {
            rt.pending.insert(uid.into(), serial);
            rt.starting.insert(uid.into());
            rt.steam_progress
                .insert(uid.into(), (serial, super::Stage::License));
        }
        rt.pending.insert("replaced".into(), 9);
        rt.set_steam_progress("client", 5, ReadyState::Waiting);
        rt.cancel_license_checks();
        assert!(!rt.pending.contains_key("waiting") && !rt.starting.contains("waiting"));
        assert!(!rt.steam_progress.contains_key("waiting"));
        assert_eq!(rt.pending["client"], 5);
        assert_eq!(rt.pending["replaced"], 9);
        assert_eq!(rt.starting.len(), 2);
    }

    #[test]
    fn steam_progress_tracks_each_game_and_only_redraws_on_change() {
        let mut rt = Runtime::default();
        rt.pending.insert("one".into(), 1);
        rt.pending.insert("two".into(), 2);
        assert!(rt.set_steam_progress("one", 1, ReadyState::Updating));
        assert!(!rt.set_steam_progress("one", 1, ReadyState::Updating));
        assert_eq!(rt.steam_launch_status("one"), Some("Обновление Steam…"));
        assert_eq!(rt.steam_launch_status("two"), None);
        assert!(rt.set_steam_progress("two", 2, ReadyState::Updating));
        assert!(rt.set_steam_progress("one", 1, ReadyState::Waiting));
        assert_eq!(rt.steam_launch_status("one"), Some("Вход в Steam…"));
        assert!(rt.set_steam_progress("one", 1, ReadyState::Ready));
        assert_eq!(rt.steam_launch_status("one"), None);
        assert_eq!(rt.pending["one"], 1);
        assert_eq!(rt.steam_launch_status("two"), Some("Обновление Steam…"));
    }

    #[test]
    fn handoff_stops_cancellation_and_rejects_stale_completions() {
        let mut rt = Runtime::default();
        let uid = "deadlock";
        rt.pending.insert(uid.into(), 7);
        rt.starting.insert(uid.into());
        rt.playing.insert(uid.into());
        assert!(!rt.commit_steam_launch(uid, 6));
        assert!(rt.commit_steam_launch(uid, 7));
        assert!(rt.pending.remove(uid).is_none());
        assert!(rt.owns_steam_handoff(uid, 7));
        assert!(rt.starting.contains(uid));
        assert!(!rt.fail_steam_launch(uid, 6));
        assert!(rt.fail_steam_launch(uid, 7));
        assert!(!rt.playing.contains(uid) && !rt.starting.contains(uid));
        rt.pending.insert(uid.into(), 8);
        assert!(rt.commit_steam_launch(uid, 8));
        assert!(!rt.owns_steam_handoff(uid, 7));
        assert!(!rt.fail_steam_launch(uid, 7));
        assert!(rt.owns_steam_handoff(uid, 8));
        rt.end_launch(uid);
        assert!(!rt.owns_steam_handoff(uid, 8));
    }

    #[test]
    fn cancelled_steam_poll_cannot_end_or_relabel_a_new_launch() {
        let mut rt = Runtime::default();
        let uid = "same-game";
        rt.pending.insert(uid.into(), 7);
        assert!(rt.set_steam_progress(uid, 7, ReadyState::Updating));
        rt.pending.remove(uid);
        rt.end_launch(uid);
        assert!(!rt.fail_steam_launch(uid, 7));
        assert!(rt.steam_progress.is_empty());
        rt.pending.insert(uid.into(), 8);
        rt.starting.insert(uid.into());
        rt.playing.insert(uid.into());
        rt.steam_launches.insert(uid.into(), (10, 42));
        assert!(rt.set_steam_progress(uid, 8, ReadyState::Waiting));
        assert!(!rt.set_steam_progress(uid, 7, ReadyState::Updating));
        assert!(!rt.set_steam_progress(uid, 7, ReadyState::Ready));
        assert!(!rt.fail_steam_launch(uid, 7));
        assert_eq!(rt.pending[uid], 8);
        assert_eq!(rt.steam_launch_status(uid), Some("Вход в Steam…"));
        assert!(rt.playing.contains(uid) && rt.starting.contains(uid));
        assert_eq!(rt.steam_launches[uid], (10, 42));
        assert!(rt.fail_steam_launch(uid, 8));
        assert!(rt.pending.is_empty() && rt.starting.is_empty() && rt.playing.is_empty());
        assert!(rt.steam_progress.is_empty() && rt.steam_launches.is_empty());
    }
}
