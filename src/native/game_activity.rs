//! A positive process match for one launch. Never cache absence or use a
//! previous launch's observation to decide whether game files can be changed.
use super::activity_index::{helper, image_path, normalized};
use std::{
    os::windows::io::{AsRawHandle, OwnedHandle},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::WaitForSingleObject,
};

pub(crate) struct GameActivity {
    dir: Option<PathBuf>,
    executable: Option<PathBuf>,
    process: Option<OwnedHandle>,
}

impl GameActivity {
    pub(crate) fn new(dir: &Path, executable: Option<&Path>) -> Self {
        Self {
            dir: normalized(dir),
            executable: executable.and_then(normalized),
            process: None,
        }
    }

    pub(crate) fn running(&mut self) -> bool {
        let Some(dir) = self.dir.as_deref() else {
            return false;
        };
        observe(
            dir,
            self.executable.as_deref(),
            &mut self.process,
            |process| match unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } {
                WAIT_TIMEOUT => Some(true),
                WAIT_OBJECT_0 => Some(false),
                _ => None,
            },
            |visit| super::any_process_image(visit),
            |pid| super::process_image(pid, true),
        )
    }
}

fn observe<H>(
    dir: &Path,
    executable: Option<&Path>,
    cached: &mut Option<H>,
    live: impl Fn(&H) -> Option<bool>,
    scan: impl FnOnce(&mut dyn FnMut(u32, &str) -> bool) -> bool,
    reopen: impl Fn(u32) -> Option<(H, String)>,
) -> bool {
    if cached.as_ref().and_then(&live) == Some(true) {
        return true;
    }
    *cached = None;
    scan(&mut |pid, image| {
        let Some(path) = image_path(image) else {
            return false;
        };
        // A crash reporter can outlive the game. Never pin a helper unless
        // that exact file is the selected executable in this installation.
        if !path.starts_with(dir) || (Some(path.as_ref()) != executable && helper(&path)) {
            return false;
        }
        // Request SYNCHRONIZE only for a matching process. Recheck the image
        // on the handle we keep since the PID could already have been reused.
        if let Some((handle, current)) = reopen(pid) {
            if current != image {
                return false;
            }
            match live(&handle) {
                Some(true) => *cached = Some(handle),
                Some(false) => return false,
                None => {}
            }
        }
        // A restricted process may permit only the original read-only query.
        // Its image still counts for this sample, just as in active().
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = "d:\\games\\one\\";
    const GAME: &str = "d:\\games\\one\\bin\\game.exe";
    const OTHER: &str = "d:\\games\\one-more\\game.exe";

    fn sample(game: &GameActivity, cached: &mut Option<u32>, images: &[(u32, &str)]) -> bool {
        observe(
            game.dir.as_deref().unwrap(),
            game.executable.as_deref(),
            cached,
            |handle| Some(images.iter().any(|(pid, _)| pid == handle)),
            |visit| images.iter().any(|&(pid, path)| visit(pid, path)),
            |pid| {
                let &(_, image) = images.iter().find(|(id, _)| *id == pid)?;
                Some((pid, image.to_owned()))
            },
        )
    }

    #[test]
    fn lingering_helpers_neither_confirm_a_launch_nor_extend_playtime() {
        let game = GameActivity::new(Path::new(DIR), None);
        for helper in [
            r"d:\games\one\bin\crashreportclient.exe",
            r"d:\games\one\unitycrashhandler64.exe",
            r"d:\games\one\updater.exe",
        ] {
            let mut cached = None;
            assert!(!sample(&game, &mut cached, &[(1, helper)]));
            assert_eq!(cached, None);
            assert!(sample(&game, &mut cached, &[(1, helper), (2, GAME)]));
            assert_eq!(cached, Some(2));
            assert!(!sample(&game, &mut cached, &[(1, helper), (3, OTHER)]));
            assert_eq!(cached, None);
        }
    }

    #[test]
    fn only_the_selected_executable_can_override_a_helper_name() {
        let game = GameActivity::new(
            Path::new(r"\\?\D:\Games\One"),
            Some(Path::new("D:/Games/One/Bin/Updater.exe")),
        );
        let mut cached = None;
        let others = [
            (1, r"d:\games\one\updater.exe"),
            (2, r"d:\games\one-more\bin\updater.exe"),
            (3, r"d:\games\one\bin\crashreportclient.exe"),
        ];
        assert!(!sample(&game, &mut cached, &others));
        let selected = (4, r"\\?\d:\games\one\bin\updater.exe");
        assert!(sample(&game, &mut cached, &[selected]));
        assert_eq!(cached, Some(4));
        assert!(!sample(&game, &mut cached, &others));
        let successor = (5, r"d:\games\one\bin\crashteam.exe");
        assert!(sample(&game, &mut cached, &[successor]));
        assert_eq!(cached, Some(5));
    }

    #[test]
    fn a_live_process_skips_enumeration_and_exit_rechecks_the_same_directory() {
        fn assert_send<T: Send>() {}
        assert_send::<GameActivity>();
        let mut cached = None;
        assert!(observe(
            Path::new(DIR),
            None,
            &mut cached,
            |_| Some(true),
            |visit| visit(1, OTHER) || visit(2, GAME),
            |pid| {
                assert_eq!(pid, 2);
                Some((10, GAME.into()))
            },
        ));
        assert!(observe(
            Path::new(DIR),
            None,
            &mut cached,
            |h| Some(*h == 10),
            |_| panic!("unexpected scan"),
            |_| unreachable!(),
        ));
        assert!(observe(
            Path::new(DIR),
            None,
            &mut cached,
            |h| Some(*h == 11),
            |visit| visit(2, GAME) || visit(3, GAME),
            |pid| Some((if pid == 2 { 10 } else { 11 }, GAME.into())),
        ));
        assert_eq!(cached, Some(11));
        assert!(!observe(
            Path::new(DIR),
            None,
            &mut cached,
            |_| Some(false),
            |visit| visit(4, OTHER),
            |_| unreachable!(),
        ));
        assert_eq!(cached, None);
    }

    #[test]
    fn reused_pid_cannot_pin_an_unrelated_process() {
        let mut cached = Some(10);
        assert!(!observe(
            Path::new(DIR),
            None,
            &mut cached,
            |h| Some(*h != 10),
            |visit| visit(2, GAME),
            |_| Some((11, OTHER.into())),
        ));
        assert_eq!(cached, None);
    }

    #[test]
    fn failed_wait_or_restricted_access_falls_back_to_each_fresh_sample() {
        let mut cached = Some(10);
        for handle in [None, Some((11, GAME.into()))] {
            assert!(observe(
                Path::new(DIR),
                None,
                &mut cached,
                |_| None,
                |visit| visit(2, GAME),
                |_| handle.clone(),
            ));
            assert_eq!(cached, None);
        }
        assert!(!observe(
            Path::new(DIR),
            None,
            &mut cached,
            |_| unreachable!(),
            |_| false,
            |_| unreachable!(),
        ));
    }
}
