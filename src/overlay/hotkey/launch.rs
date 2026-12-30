//! Discover a game which opened behind the fullscreen launcher. Window titles
//! and the publisher's process ID cannot identify the selected installation.
use super::*;
use windows_sys::Win32::{
    Foundation::LPARAM,
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
    UI::WindowsAndMessaging::EnumWindows,
};

impl Candidate {
    // Prefer a real game over its bootstrapper, then the largest drawable
    // client (a game and its splash can belong to the same executable).
    fn launch_rank(&self, image: &Path, games: &[Candidate], area: i64) -> Option<(bool, i64)> {
        let image = normalized(image)?;
        if !self.covers(&image)
            || ((!self.exact || image != self.path)
                && crate::native::activity_index::helper(&image))
            || select(games, &image) != Some(&self.session)
        {
            return None;
        }
        Some((!crate::runtime::is_loader(&image), area))
    }

    pub(in crate::overlay) fn owns_surface(&self, window: Surface) -> bool {
        window
            .executable()
            .as_deref()
            .and_then(normalized)
            .is_some_and(|image| self.covers(&image))
    }
}

impl Surface {
    fn launch_area(self) -> Option<i64> {
        let hwnd = self.hwnd as HWND;
        if self.pid == std::process::id() || !self.valid() || !self.game_surface() {
            return None;
        }
        let mut cloaked = 0u32;
        unsafe {
            if IsWindowEnabled(hwnd) == 0
                || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE != 0
                || (DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED as u32,
                    (&mut cloaked as *mut u32).cast(),
                    std::mem::size_of_val(&cloaked) as u32,
                ) >= 0
                    && cloaked != 0)
            {
                return None;
            }
        }
        // A fullscreen game can start minimized behind Big Picture. Its
        // client rect is then empty. Treat it as a last resort and restore
        // without activation before re-checking its real size and owner.
        if unsafe { IsIconic(hwnd) } != 0 {
            return Some(0);
        }
        let rect = self.client_rect()?;
        let width = i64::from(rect.right) - i64::from(rect.left);
        let height = i64::from(rect.bottom) - i64::from(rect.top);
        (width >= 128 && height >= 96).then(|| width.saturating_mul(height))
    }

    pub(in crate::overlay) fn launch_target(self, target: &Candidate, games: &[Candidate]) -> bool {
        self.launch_area().is_some()
            && self
                .executable()
                .is_some_and(|image| target.launch_rank(&image, games, 0).is_some())
    }

    // Only on a background executor. EnumWindows returns in Z order, so keep
    // the first window on ties. The caller rechecks identity before activation.
    pub(in crate::overlay) fn launch_window(
        target: &Candidate,
        games: &[Candidate],
    ) -> Option<Self> {
        unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
            if IsWindowVisible(hwnd) != 0 {
                if let Some(window) = Surface::identify(hwnd) {
                    (*(data as *mut Vec<Surface>)).push(window);
                }
            }
            1
        }
        let mut windows = Vec::<Surface>::new();
        if unsafe { EnumWindows(Some(collect), &mut windows as *mut _ as LPARAM) } == 0 {
            return None;
        }
        windows
            .into_iter()
            .rev()
            .filter_map(|window| {
                let area = window.launch_area()?;
                Some((
                    (area > 0, target.launch_rank(&window.executable()?, games, area)?),
                    window,
                ))
            })
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, window)| window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(target: Target, dir: &str) -> Candidate {
        Candidate::new(
            1,
            &crate::fixtures::library()[0],
            &Launch {
                target,
                dir: dir.into(),
                bytes: 42,
            },
        )
        .unwrap()
    }

    #[test]
    fn couch_game_window_prefers_game_over_loader_and_splash_across_stores() {
        for target in [
            Target::Steam(42),
            Target::Epic("sample".into()),
            Target::File(r"D:\Games\Demo\Launcher.exe".into()),
        ] {
            let game = candidate(target, r"D:\Games\Demo");
            let games = std::slice::from_ref(&game);
            let rank = |exe: &str, area| game.launch_rank(Path::new(exe), games, area);
            let main = rank(r"d:\games\demo\bin\Game.exe", 900_000).unwrap();
            let loader = rank(r"D:\Games\Demo\Launcher.exe", 2_000_000).unwrap();
            let splash = rank(r"d:\games\demo\bin\Game.exe", 100_000).unwrap();
            assert!(main > loader && main > splash);
            assert!(rank(r"D:\Games\Demo\CrashReportClient.exe", 100_000).is_none());
            assert!(rank(r"D:\Games\Demo2\Game.exe", 100_000).is_none());
        }
    }

    #[test]
    fn couch_game_window_requires_the_selected_copy_and_unique_session() {
        let exe = Path::new(r"C:\Users\Me\Downloads\Demo.exe");
        let game = candidate(Target::File(exe.into()), r"C:\Users\Me\Downloads");
        let games = std::slice::from_ref(&game);
        assert!(game.launch_rank(exe, games, 1).is_some());
        assert!(game
            .launch_rank(&exe.with_file_name("Other.exe"), games, 1)
            .is_none());
        let mut other = game.clone();
        other.session.profile += 1;
        assert!(game.launch_rank(exe, &[game.clone(), other], 1).is_none());
    }
}
