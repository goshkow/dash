//! Prefer the active, DASH-owned client to a newly discovered installation.
//! This reference can authorize a direct handoff only. It cannot authorize
//! starting, updating or shutting down a Steam process.
use super::*;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::{
    Foundation::WAIT_TIMEOUT,
    System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Binding {
    pub(super) pid: u32,
    generation: u64,
}

fn bind(state: &SessionState, root: &Path, alive: impl FnOnce(u32) -> bool) -> Option<Binding> {
    let pid = state.spawned_pid?;
    (pid != 0
        && state.owned_by_dash
        && state.hidden_desktop
        && !state.retiring
        && state.steam_root.as_deref() == Some(root)
        && alive(pid))
    .then_some(Binding {
        pid,
        generation: state.child_gen,
    })
}

pub(super) fn current(root: &Path) -> Option<Binding> {
    let mgr = session().lock().ok()?;
    let state = &mgr.state;
    bind(state, root, |pid| state.cloud.owns_live(Some(pid)))
}

pub(super) fn installation() -> Option<Installation> {
    let root = super::super::steam_runtime::managed_root();
    let binding = current(&root)?;
    Some(Installation(root, Some(Live::Child(binding))))
}

// A Steam self-update can replace both the child and the core images. The
// successor can receive a game, but never becomes our child or a Cloud owner.
pub(super) enum Live {
    Child(Binding),
    // A verified, already signed-in client. No restart, Cloud, mute,
    // account selection, maintenance, suspension or shutdown rights.
    Borrowed {
        pid: u32,
        user: u32,
        process: OwnedHandle,
        _binary: fs::File,
    },
    Updated {
        pid: u32,
        user: u32,
        generation: u64,
        process: OwnedHandle,
        _binary: fs::File,
        _setup: fs::File,
    },
}

fn unowned_generation(root: &Path) -> Result<u64, &'static str> {
    let mgr = session().lock().map_err(|_| FAILED)?;
    successor_generation(&mgr.state, root)
}

fn successor_generation(state: &SessionState, root: &Path) -> Result<u64, &'static str> {
    if state.retiring
        || state.steam_root.as_deref().is_some_and(|p| p != root)
        || state.cloud.owns_live(state.spawned_pid)
    {
        return Err(CHANGED);
    }
    Ok(state.child_gen)
}

fn sample() -> (u32, u32) {
    (number(ACTIVE, "pid"), number(ACTIVE, "ActiveUser"))
}

fn stable(before: (u32, u32), after: (u32, u32)) -> bool {
    before == after && !matches!(before.0, 0 | u32::MAX) && !matches!(before.1, 0 | u32::MAX)
}

fn pin_process(pid: u32) -> Result<OwnedHandle, &'static str> {
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return Err(CHANGED);
    }
    // SAFETY: OpenProcess returned this new, non-null handle exclusively to us.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn check_process(
    process: &OwnedHandle,
    root: &Path,
    pid: u32,
    user: u32,
) -> Result<(), &'static str> {
    let handle = process.as_raw_handle();
    if !image_for_handle(handle)
        .is_some_and(|path| isolation::same(Path::new(&path), &root.join("steam.exe")))
        || !stable((pid, user), sample())
        || unsafe { WaitForSingleObject(handle, 0) } != WAIT_TIMEOUT
    {
        return Err(CHANGED);
    }
    Ok(())
}

// Registration is only a way of identifying an existing session. A path
// alone is never permission to start the user's copy of Steam.
pub(super) fn registered() -> Result<Option<Installation>, &'static str> {
    let (pid, user) = sample();
    if matches!(pid, 0 | u32::MAX) {
        return Ok(None);
    }
    let Some(root) = isolation::registered_root() else {
        return Ok(None);
    };
    let exe = root.join("steam.exe");
    if !running(pid, &exe) {
        return Ok(None);
    }
    if !stable((pid, user), sample()) {
        return Err(CHANGED);
    }
    let process = pin_process(pid)?;
    let pin = Live::Borrowed {
        pid,
        user,
        process,
        _binary: verified_launch_binary(&exe)?,
    };
    pin.check(&root, pid)?;
    Ok(Some(Installation(root, Some(pin))))
}

// Only called on a worker. Probe before the cold-start exclusion, including
// when an updater replaced the process without changing the package versions.
// Keep the verified image and the nonblocking publication guard until dispatch.
pub(super) fn after_update() -> Result<Option<Installation>, &'static str> {
    let root = super::super::steam_runtime::managed_root();
    let exe = root.join("steam.exe");
    let (pid, user) = sample();
    if !running(pid, &exe) {
        return Ok(None);
    }
    if !stable((pid, user), sample()) || !isolation::marked_root(&root) {
        return Err(CHANGED);
    }
    let generation = unowned_generation(&root)?;
    let process = pin_process(pid)?;
    let setup = super::super::steam_runtime::try_setup_lock(&root)?;
    let pin = Live::Updated {
        pid,
        user,
        generation,
        process,
        _binary: verified_launch_binary(&exe)?,
        _setup: setup,
    };
    pin.check(&root, pid)?;
    if !super::super::steam_runtime::published_for_live_client(&root) {
        return Err(CHANGED);
    }
    Ok(Some(Installation(root, Some(pin))))
}

impl Live {
    pub(super) fn pid(&self) -> u32 {
        match self {
            Self::Child(child) => child.pid,
            Self::Updated { pid, .. } | Self::Borrowed { pid, .. } => *pid,
        }
    }

    pub(super) fn reuse_only(&self) -> bool {
        !matches!(self, Self::Child(_))
    }

    pub(super) fn borrowed(&self) -> bool {
        matches!(self, Self::Borrowed { .. })
    }

    pub(super) fn check_owner(&self, owner: u64) -> Result<(), &'static str> {
        if matches!(self, Self::Updated { user, .. } | Self::Borrowed { user, .. } if *user != owner as u32)
        {
            return Err(WRONG_USER);
        }
        Ok(())
    }

    // Recheck the pinned process after reading IPC and window state. A PID
    // or installation directory by itself cannot authorize a handoff.
    pub(super) fn check(&self, root: &Path, pid: u32) -> Result<(), &'static str> {
        if pid != self.pid() || number(ACTIVE, "pid") != pid {
            return Err(CHANGED);
        }
        if self.borrowed() {
            if !registered_at(root) || other_writer(0, None, pid) != Some(false) {
                return Err(CHANGED);
            }
        } else if !super::super::steam_runtime::is_managed_root(root)
            || !isolation::marked_root(root)
            || !desktop::on_dash_desktop(pid)
            || other_writer(0, None, pid) != Some(false)
        {
            return Err(CHANGED);
        }
        match self {
            Self::Borrowed { user, process, .. } => check_process(process, root, pid, *user),
            Self::Child(child) if current(root) == Some(*child) => Ok(()),
            Self::Child(_) => Err(CHANGED),
            Self::Updated {
                user,
                generation,
                process,
                ..
            } => {
                // The checks above already excluded every other writer and
                // validated the private layout. This pinned process is not our
                // child, so it must never become a cold-start exception.
                if unowned_generation(root)? != *generation {
                    return Err(CHANGED);
                }
                check_process(process, root, pid, *user)
            }
        }
    }
}

pub(super) fn readiness(status: State) -> Result<ReadyState, &'static str> {
    match status {
        State::Ready => Ok(ReadyState::Ready),
        State::Connecting => Ok(ReadyState::Waiting),
        State::Closed => Err(CHANGED),
        State::DifferentUser => Err(WRONG_USER),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_live_background_child_can_be_reused() {
        let root = Path::new(r"D:\DASH\steam-runtime");
        let mut s = SessionState::default();
        s.spawned(root, 32);
        let pin = bind(&s, root, |pid| pid == 32).unwrap();
        s.register(1);
        s.unregister(1, false).unwrap();
        assert_eq!(bind(&s, root, |_| true), Some(pin));
        assert!(bind(&s, root, |_| false).is_none());
        assert!(bind(&s, Path::new(r"D:\Steam"), |_| true).is_none());
        s.retiring = true;
        assert!(bind(&s, root, |_| true).is_none());
        s.retiring = false;
        s.hidden_desktop = false;
        assert!(bind(&s, root, |_| true).is_none());
        s.hidden_desktop = true;
        s.owned_by_dash = false;
        assert!(bind(&s, root, |_| true).is_none());
        s.spawned(root, 32);
        assert_ne!(bind(&s, root, |_| true), Some(pin));
        s.spawned(root, 40);
        assert_ne!(bind(&s, root, |_| true), Some(pin));
    }

    #[test]
    fn updated_client_requires_one_stable_active_pid_and_account() {
        let current = (34, 57);
        assert!(stable(current, current));
        for invalid in [(0, 57), (u32::MAX, 57), (34, 0), (34, u32::MAX)] {
            assert!(!stable(invalid, invalid));
        }
        for changed in [(35, 57), (34, 58), (35, 58)] {
            assert!(!stable(current, changed));
        }
    }

    #[test]
    fn updated_client_is_pinned_without_start_or_owner_switch_rights() {
        // Inert file handles stand in for the three guards. No process,
        // installation or account is consulted by these permission checks.
        let pin = Live::Updated {
            pid: 34,
            user: 57,
            generation: 1,
            process: tempfile::tempfile().unwrap().into(),
            _binary: tempfile::tempfile().unwrap(),
            _setup: tempfile::tempfile().unwrap(),
        };
        assert_eq!(pin.check_owner(0x0110_0001_0000_0039), Ok(()));
        assert_eq!(pin.check_owner(0x0110_0001_0000_003a), Err(WRONG_USER));
        let mut client = super::super::tests::test_client(42);
        client.private_install = true;
        client.connection = connection(Some(pin.pid()));
        client.binding = Some(pin);
        assert!(client.reuse_only());
        assert!(!client.started_by_dash());
        assert_eq!(client.connection.check(true, 34), Ok(()));
        assert_eq!(client.connection.check(false, 34), Err(CHANGED));
        assert_eq!(client.connection.check(true, 35), Err(CHANGED));
    }

    #[test]
    fn borrowed_client_requires_the_same_user_and_cannot_reopen_after_exit() {
        let pin = Live::Borrowed {
            pid: 34,
            user: 57,
            process: tempfile::tempfile().unwrap().into(),
            _binary: tempfile::tempfile().unwrap(),
        };
        assert_eq!(pin.check_owner(0x0110_0001_0000_0039), Ok(()));
        assert_eq!(pin.check_owner(0x0110_0001_0000_003a), Err(WRONG_USER));
        assert!(pin.borrowed() && pin.reuse_only());
        let client = Client::for_launch(
            Some(Installation(PathBuf::from(r"D:\Steam"), Some(pin))),
            0x0110_0001_0000_0039,
            42,
            true,
        )
        .unwrap();
        assert_eq!(client.connection, Connection::Attached(34));
        assert!(client.reuse_only());
        assert!(!client.managed());
        assert!(!client.started_by_dash());
        assert_eq!(client.connection.check(false, 34), Err(CHANGED));
        assert_eq!(client.connection.check(true, 35), Err(CHANGED));
        assert!(client.start_args().is_err());
        assert!(client.launch_command("", None).is_err());
    }

    #[test]
    fn updated_client_cannot_replace_a_retiring_or_unrelated_child() {
        let root = Path::new(r"D:\DASH\steam-runtime");
        let mut state = SessionState::default();
        state.spawned(root, 31);
        // The synthetic child has no live handle. Looking up its replacement
        // never changes the ownership fields or rebinds shutdown to another PID.
        let previous = successor_generation(&state, root).unwrap();
        assert_eq!(state.spawned_pid, Some(31));
        assert!(!owns_active_process(state.spawned_pid, 32, true));
        assert_eq!(
            successor_generation(&state, Path::new(r"D:\Steam")),
            Err(CHANGED)
        );
        state.retiring = true;
        assert_eq!(successor_generation(&state, root), Err(CHANGED));
        state.spawned(root, 33);
        assert_ne!(successor_generation(&state, root).unwrap(), previous);
    }

    #[test]
    fn reuse_cannot_start_a_new_client_or_switch_accounts() {
        assert!(matches!(readiness(State::Ready), Ok(ReadyState::Ready)));
        assert!(matches!(
            readiness(State::Connecting),
            Ok(ReadyState::Waiting)
        ));
        assert!(matches!(readiness(State::DifferentUser), Err(WRONG_USER)));
        assert!(matches!(readiness(State::Closed), Err(CHANGED)));
    }
}
