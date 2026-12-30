//! Observe only the current launch initiated by DASH. An unavailable log or
//! an ambiguous response is never proof that Steam needs user interaction.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use zeroize::Zeroizing;

const LOGS: [&str; 3] = ["steamui_login.txt", "console_log.txt", "connection_log.txt"];
const LIMIT: u64 = 32 * 1024;
type Id = (u32, u32, u32);

fn id(info: &BY_HANDLE_FILE_INFORMATION) -> Id {
    (
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    )
}

// Hold the directory against replacement only during the probe, never while
// Steam starts or rotates its logs.
fn directory(path: &Path) -> io::Result<(File, Id)> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
        || info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
            != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok((file, id(&info)))
}

fn open(path: &Path) -> io::Result<(File, Id, u64)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let info = crate::install::file_info(&file)?;
    if info.nNumberOfLinks != 1 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let len = (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow);
    Ok((file, id(&info), len))
}

/// A bounded snapshot of new complete log records. Fail closed on rotation,
/// truncation, changed directories or partial writes. No handles survive a read.
#[derive(Clone)]
pub(super) struct Checkpoint {
    root: Id,
    logs: Option<Id>,
    file: Option<Id>,
    name: &'static str,
    offset: u64,
    boundary: Option<[u8; 32]>,
}

impl Checkpoint {
    #[cfg(test)]
    pub(super) fn begin(root: &Path, name: &'static str) -> Option<Self> {
        Self::capture(root, name, false)
    }

    #[cfg(test)]
    pub(super) fn guarded(root: &Path, name: &'static str) -> Option<Self> {
        Self::capture(root, name, true)
    }

    /// Allow an initially absent log file (e.g., `cloud_log.txt` on a fresh
    /// install) to start at offset 0 and track bytes once Steam creates it.
    pub(super) fn guarded_or_missing(root: &Path, name: &'static str) -> Option<Self> {
        if let Some(cp) = Self::capture(root, name, true) {
            return Some(cp);
        }
        let (_r, root_id) = directory(root).ok()?;
        let logs = root.join("logs");
        let logs_id = match directory(&logs) {
            Ok((_l, id)) => {
                if !matches!(open(&logs.join(name)), Err(e) if e.kind() == io::ErrorKind::NotFound)
                {
                    return None;
                }
                Some(id)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        Some(Self {
            root: root_id,
            logs: logs_id,
            file: None,
            name,
            offset: 0,
            boundary: None,
        })
    }

    // Both cursors are at complete record boundaries. An earlier watcher
    // may delegate this line only if the peer's own slice includes its start.
    pub(super) fn covers(&self, start: &Self, relative_byte: usize) -> bool {
        self.root == start.root
            && self.logs == start.logs
            && self.name == start.name
            && self.file == start.file
            && start
                .offset
                .checked_add(relative_byte as u64)
                .is_some_and(|at| at >= self.offset)
    }

    // Detect a truncate-and-rewrite even when the file ID and length match.
    // Do not keep any text from the previous session.
    fn boundary(file: &mut File, offset: u64) -> Option<[u8; 32]> {
        use sha2::{Digest, Sha256};
        let length = offset.min(256) as usize;
        let mut bytes = Zeroizing::new([0u8; 256]);
        file.seek(SeekFrom::Start(offset - length as u64)).ok()?;
        file.read_exact(&mut bytes[..length]).ok()?;
        Some(Sha256::digest(&bytes[..length]).into())
    }

    fn capture(root: &Path, name: &'static str, guarded: bool) -> Option<Self> {
        let (_r, root_id) = directory(root).ok()?;
        let logs = root.join("logs");
        let (_l, logs_id) = directory(&logs).ok()?;
        let (mut handle, file, offset) = open(&logs.join(name)).ok()?;
        if offset != 0 {
            handle.seek(SeekFrom::Start(offset - 1)).ok()?;
            let mut last = [0];
            handle.read_exact(&mut last).ok()?;
            if last != [b'\n'] {
                return None;
            }
        }
        let boundary = if guarded {
            Some(Self::boundary(&mut handle, offset)?)
        } else {
            None
        };
        Some(Self {
            root: root_id,
            logs: Some(logs_id),
            file: Some(file),
            name,
            offset,
            boundary,
        })
    }

    #[cfg(test)]
    pub(super) fn records(&self, root: &Path) -> Option<Zeroizing<String>> {
        self.records_or_empty(root)
            .filter(|records| !records.is_empty())
    }

    // An intact file with no new bytes is distinct from a missing file,
    // invalid boundary, changed directory, rotation or partial record.
    pub(super) fn records_or_empty(&self, root: &Path) -> Option<Zeroizing<String>> {
        let (_r, root_id) = directory(root).ok()?;
        if self.root != root_id {
            return None;
        }
        let logs = root.join("logs");
        let logs_id = match directory(&logs) {
            Ok((_l, id)) => id,
            Err(e) if e.kind() == io::ErrorKind::NotFound && self.file.is_none() => {
                return Some(Zeroizing::new(String::new()));
            }
            Err(_) => return None,
        };
        if let Some(expected_logs) = self.logs {
            if expected_logs != logs_id {
                return None;
            }
        }
        let (mut file, id, len) = match open(&logs.join(self.name)) {
            Ok(opened) => opened,
            Err(e) if e.kind() == io::ErrorKind::NotFound && self.file.is_none() => {
                return Some(Zeroizing::new(String::new()));
            }
            Err(_) => return None,
        };
        if let Some(expected_file) = self.file {
            if id != expected_file {
                return None;
            }
        }
        if len.checked_sub(self.offset)? > 256 * 1024 {
            return None;
        }
        if let Some(expected) = self.boundary {
            if Self::boundary(&mut file, self.offset)? != expected {
                return None;
            }
        }
        file.seek(SeekFrom::Start(self.offset)).ok()?;
        let mut records = Zeroizing::new(String::new());
        file.take(len - self.offset)
            .read_to_string(&mut records)
            .ok()?;
        (records.len() as u64 == len - self.offset
            && (records.is_empty() || records.ends_with('\n')))
        .then_some(records)
    }
}

#[derive(Clone, Copy)]
enum Tail {
    Missing,
    Known(Id, u64),
    Unreadable,
}

impl Tail {
    fn begin(path: &Path) -> Self {
        match open(path) {
            Ok((_, id, len)) => Self::Known(id, len),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::Missing,
            Err(_) => Self::Unreadable,
        }
    }

    fn poll(
        &mut self,
        path: &Path,
        parse: impl Fn(&str) -> Option<LoginEvent>,
    ) -> Option<LoginEvent> {
        let (mut file, id, len) = open(path).ok()?;
        let offset = match *self {
            Self::Missing => 0,
            Self::Known(old, pos) if id == old && len >= pos => pos,
            _ => {
                // A replacement may contain an earlier login. Start at its EOF.
                *self = Self::Known(id, len);
                return None;
            }
        };
        *self = Self::Known(id, offset);
        if offset == len {
            return None;
        }
        // A single preceding delimiter distinguishes a new line from a
        // continuation of a line that was already present before spawn.
        let start = offset.saturating_sub(1).max(len.saturating_sub(LIMIT));
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut bytes = Zeroizing::new(vec![0u8; (len - start) as usize]);
        file.read_exact(&mut bytes).ok()?;
        let end = bytes.iter().rposition(|b| *b == b'\n')? + 1;
        *self = Self::Known(id, start + end as u64);
        let first = if start != 0 || offset != 0 {
            bytes.iter().position(|b| *b == b'\n')? + 1
        } else {
            0
        };
        bytes[first..end].make_ascii_lowercase();
        bytes[first..end]
            .rsplit(|b| *b == b'\n')
            .find_map(|line| parse(std::str::from_utf8(line).ok()?))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoginEvent {
    Rejected,
    Pending,
    Success,
    LoadingLibrary,
    LibraryReady,
}

fn event(line: &str, ui: bool) -> Option<LoginEvent> {
    use LoginEvent::*;
    if line.contains("logonsuccess") || line.contains("logon success response") {
        return Some(Success);
    }
    if line.contains("steam guard") || line.contains("steamguard") || line.contains("twofactor") {
        return Some(Pending);
    }
    let change = if ui { "setloginstate" } else { "logonfailure" };
    let (prefix, state) = line.split_once(change)?;
    let separator = |c: char| !c.is_ascii_alphanumeric() && c != '_';
    if prefix.ends_with(|c| !separator(c)) || state.starts_with(|c| !separator(c)) {
        return None;
    }
    if !ui {
        return Some(if state.contains("invalid password") {
            Rejected
        } else {
            Pending
        });
    }
    // The current state also appears in Steam's log prefix. Only the
    // destination of SetLoginState can request an interactive sign-in.
    let (from, to) = state
        .rsplit_once("->")
        .or_else(|| state.rsplit_once("=>"))
        .or_else(|| state.rsplit_once(" to "))
        .unwrap_or(("", state));
    let to = to.trim_start_matches(separator);
    let next = to.split(separator).next()?;
    let was = |state: &str| prefix.contains(state) || from.contains(state);
    if next == "waitingforcredentials" {
        return (!was(next)).then_some(Rejected);
    }
    if next == "waitingforlibraryready" {
        return Some(LoadingLibrary);
    }
    if matches!(next, "success" | "loggedin") {
        return Some(LibraryReady);
    }
    if was("waitingforcredentials") && !next.is_empty() {
        return Some(Pending);
    }
    if was("waitingforserverresponse")
        && to
            .strip_prefix("invalid password")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(separator))
    {
        return Some(Rejected);
    }
    (next == "timeout" || state.contains("waitingforserverresponse") || state.contains("loggedin"))
        .then_some(Pending)
}

// Only Steam's anonymous CM rejection identifies the failed handshake.
// A reply for an authenticated account is never used to select the player.
// Network failures, Guard challenges and progress are not bad passwords.
fn connection_event(line: &str) -> Option<LoginEvent> {
    let (prefix, rest) = line.split_once("recvmsgclientlogonresponse()")?;
    if !prefix.is_empty() && !prefix.ends_with([' ', '\t', ':']) {
        return None;
    }
    let body = rest.trim().strip_prefix(':')?.trim_start();
    let (account, result) = body.strip_prefix('[')?.split_once(']')?;
    let result = result.trim().strip_prefix('\'')?.strip_suffix('\'')?;
    if account == "i:0:0" && result == "invalid password" {
        return Some(LoginEvent::Rejected);
    }
    if result == "ok" {
        return Some(LoginEvent::Success);
    }
    Some(LoginEvent::Pending)
}

pub(super) struct Probe {
    root: Option<Id>,
    tails: [Tail; LOGS.len()],
    rejected: bool,
    library: Option<bool>,
    active_since: Option<(u32, Instant)>,
}

impl Probe {
    pub(super) fn begin(root: &Path) -> Self {
        let mut probe = Self {
            root: None,
            tails: [Tail::Unreadable; LOGS.len()],
            rejected: false,
            library: None,
            active_since: None,
        };
        if !crate::install::is_local_folder(root) {
            return probe;
        }
        let Ok((_guard, id)) = directory(root) else {
            return probe;
        };
        probe.root = Some(id);
        let logs = root.join("logs");
        probe.tails = match directory(&logs) {
            Ok((_logs, _)) => LOGS.map(|name| Tail::begin(&logs.join(name))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => [Tail::Missing; LOGS.len()],
            Err(_) => [Tail::Unreadable; LOGS.len()],
        };
        probe
    }

    // On a cold start ActiveUser and a successful CM response can precede
    // loading the library by several seconds. Never use a log as proof of
    // ownership. This gate runs only *after* verifying the process and user.
    pub(super) fn library_ready(&mut self, root: &Path, pid: u32, now: Instant) -> bool {
        if self.active_since.is_some_and(|(previous, _)| previous != pid) {
            self.library = None;
            self.active_since = None;
        }
        let (_, start) = *self.active_since.get_or_insert((pid, now));
        self.poll(root);
        match self.library {
            Some(true) => true,
            // A rotated or unavailable log must not permanently block play.
            Some(false) => now.saturating_duration_since(start) >= Duration::from_secs(30),
            None => now.saturating_duration_since(start) >= Duration::from_secs(8),
        }
    }

    pub(super) fn poll(&mut self, root: &Path) -> bool {
        if self.root.is_none() || !crate::install::is_local_folder(root) {
            return false;
        }
        let Ok((_guard, id)) = directory(root) else {
            return false;
        };
        if Some(id) != self.root {
            return false;
        }
        let logs = root.join("logs");
        if let Ok((_logs, _)) = directory(&logs) {
            let ui = self.tails[0].poll(&logs.join(LOGS[0]), |s| event(s, true));
            match ui {
                Some(LoginEvent::LibraryReady) => self.library = Some(true),
                Some(LoginEvent::LoadingLibrary) => self.library = Some(false),
                Some(LoginEvent::Rejected | LoginEvent::Pending) => self.library = None,
                _ => {}
            }
            let console = self.tails[1].poll(&logs.join(LOGS[1]), |s| event(s, false));
            let connection = self.tails[2].poll(&logs.join(LOGS[2]), connection_event);
            // SteamGuard / UI challenge supersedes a stale console/CM rejection.
            // Only let connection's Rejected win over a *generic* UI Pending (not
            // over SteamGuard or console Success).
            let any_success = matches!(ui, Some(LoginEvent::Success | LoginEvent::LibraryReady))
                || console == Some(LoginEvent::Success)
                || connection == Some(LoginEvent::Success);
            if any_success {
                self.rejected = false;
            } else if ui.is_some() {
                self.rejected = ui == Some(LoginEvent::Rejected)
                    || (console == Some(LoginEvent::Rejected)
                        && ui != Some(LoginEvent::Pending));
            } else if let Some(event) = console.or(connection) {
                self.rejected = event == LoginEvent::Rejected;
            }
        }
        self.rejected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    const DENIED: &str = "WaitingForServerResponse - SetLoginState: Invalid Password\r\n";
    const CONSOLE: &str = "LogonFailure (5): Invalid Password\n";

    fn append(root: &Path, log: usize, line: &str) {
        let dir = root.join("logs");
        fs::create_dir_all(&dir).unwrap();
        OpenOptions::new()
            .append(true)
            .create(true)
            .open(dir.join(LOGS[log]))
            .unwrap()
            .write_all(line.as_bytes())
            .unwrap();
    }

    const CM_DENIED: &str = "RecvMsgClientLogOnResponse() : [I:0:0] 'Invalid Password'\r\n";
    const CM_OK: &str = "RecvMsgClientLogOnResponse() : [U:1:42] 'OK'\r\n";

    #[test]
    fn game_waits_for_current_library_after_cm_login() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let now = Instant::now();
        let ready = "[WaitingForLibraryReady] SetLoginState: Success\n";
        append(root, 0, ready);
        let mut probe = Probe::begin(root);
        assert!(!probe.library_ready(root, 4, now));
        append(root, 2, CM_OK);
        append(root, 0, "SetLoginState: WaitingForLibraryReady\n");
        assert!(!probe.library_ready(root, 4, now + Duration::from_secs(9)));
        append(root, 0, ready);
        assert!(probe.library_ready(root, 4, now + Duration::from_secs(10)));
        assert!(!probe.library_ready(root, 5, now + Duration::from_secs(11)));
        assert!(probe.library_ready(root, 5, now + Duration::from_secs(19)));
    }

    #[test]
    fn connection_failure_requires_a_new_complete_anonymous_response() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        append(root, 2, CM_DENIED);
        let mut probe = Probe::begin(root);
        for wrong in [
            CM_DENIED.replace("I:0:0", "U:1:42"),
            CM_DENIED.replace("Invalid Password", "No Connection"),
            CM_DENIED.replace("Invalid Password", "Invalid Password Retry"),
            format!("Last{CM_DENIED}"),
            format!("{} extra\n", CM_DENIED.trim()),
        ] {
            append(root, 2, &wrong);
            assert!(!probe.poll(root));
        }
        append(root, 2, &format!("[12:30] {}", CM_DENIED.trim_end()));
        assert!(!probe.poll(root));
        append(root, 2, "\r\n");
        assert!(probe.poll(root));
        assert!(probe.poll(root));
        append(root, 2, CM_OK);
        assert!(!probe.poll(root));
        append(root, 2, CM_DENIED);
        append(root, 0, "SetLoginState: SteamGuard\n");
        assert!(!probe.poll(root));
        append(root, 0, DENIED);
        append(root, 2, CM_OK);
        assert!(!probe.poll(root));
        append(root, 2, CM_DENIED);
        append(root, 1, "LogonFailure: Timeout\n");
        assert!(!probe.poll(root));
    }

    #[test]
    #[ignore = "DASH_CONNECTION_FIXTURE points at a read-only Steam connection log with an anonymous failure"]
    fn connection_failure_matches_the_runtime_format() {
        let path = std::env::var_os("DASH_CONNECTION_FIXTURE").expect("connection fixture");
        let (mut file, _, size) = open(Path::new(&path)).unwrap();
        let start = size.saturating_sub(LIMIT);
        file.seek(SeekFrom::Start(start)).unwrap();
        let mut bytes = Zeroizing::new(vec![0u8; (size - start) as usize]);
        file.read_exact(&mut bytes).unwrap();
        bytes.make_ascii_lowercase();
        let mut lines = bytes.split_inclusive(|c| *c == b'\n');
        if start > 0 {
            lines.next();
        }
        // Never print or copy log data. This fixture checks the format only.
        assert!(lines.any(|s| {
            s.ends_with(b"\n")
                && std::str::from_utf8(s).ok().and_then(connection_event)
                    == Some(LoginEvent::Rejected)
        }));
    }

    #[test]
    fn rotated_connection_file_never_replays_previous_rejections() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        append(root, 2, CM_OK);
        let mut probe = Probe::begin(root);
        let path = root.join("logs").join(LOGS[2]);
        fs::rename(&path, root.join("previous")).unwrap();
        append(root, 2, CM_DENIED);
        assert!(!probe.poll(root));
        append(root, 2, CM_DENIED);
        assert!(probe.poll(root));
        append(root, 2, &CM_DENIED.replace("Invalid Password", "Timeout"));
        assert!(!probe.poll(root));
    }

    #[test]
    fn only_a_complete_new_rejection_survives_until_the_next_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        append(root, 1, CONSOLE);
        append(root, 0, DENIED);
        append(root, 0, "WaitingForServerResponse - ");
        let mut probe = Probe::begin(root);
        append(root, 0, "SetLoginState: Invalid Password\n");
        assert!(!probe.poll(root));
        append(
            root,
            0,
            "WaitingForServerResponse: logon failure response\n",
        );
        append(
            root,
            0,
            "WaitingForServerResponse - SetLoginState: Invalid ",
        );
        assert!(!probe.poll(root));
        append(root, 0, "Password\r\n");
        assert!(probe.poll(root));
        assert!(probe.poll(root));
        append(
            root,
            0,
            "Invalid Password - SetLoginState: WaitingForServerResponse\n",
        );
        assert!(!probe.poll(root));
        assert!(!probe.poll(root));
    }

    #[test]
    fn network_failures_are_not_rejections_and_guard_supersedes_console() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut probe = Probe::begin(root);
        append(
            root,
            0,
            "WaitingForServerResponse - SetLoginState: Timeout\n",
        );
        append(
            root,
            1,
            "LogonFailure: No Connection\nLogonFailure: Timeout\n",
        );
        append(root, 1, "unrelated Invalid Password\n");
        assert!(!probe.poll(root));
        append(root, 1, CONSOLE);
        assert!(probe.poll(root));
        append(root, 1, CONSOLE);
        append(root, 0, "SetLoginState: Steam Guard\n");
        assert!(!probe.poll(root));
        assert!(!probe.poll(root));
        append(root, 0, DENIED);
        append(root, 0, "SetLoginState: SteamGuard\n");
        assert!(!probe.poll(root));
        append(root, 1, CONSOLE);
        assert!(probe.poll(root));
        append(root, 1, "LogonSuccess\n");
        assert!(!probe.poll(root));
    }

    #[test]
    fn a_success_in_either_log_outweighs_a_conflicting_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut probe = Probe::begin(root);
        append(root, 0, DENIED);
        append(root, 1, "LogonSuccess\n");
        assert!(!probe.poll(root));
        assert!(!probe.poll(root));
        append(root, 0, "SetLoginState: LoggedIn\n");
        append(root, 1, CONSOLE);
        assert!(!probe.poll(root));
        append(root, 1, CONSOLE);
        assert!(probe.poll(root));
    }

    #[test]
    fn only_a_current_password_failure_interrupts_a_retry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut probe = Probe::begin(root);
        append(
            root,
            0,
            "SetLoginState: WaitingForServerResponse -> Invalid Password\n",
        );
        assert!(probe.poll(root));
        append(root, 0, "SetLoginState: Timeout\n");
        assert!(!probe.poll(root));
        append(
            root,
            0,
            "SetLoginState: WaitingForServerResponse -> LoggedIn (previous: Invalid Password)\n",
        );
        assert!(!probe.poll(root));
        append(
            root,
            0,
            "WaitingForServerResponse - SetLoginState: Invalid PasswordRetry\n",
        );
        assert!(!probe.poll(root));
        append(root, 0, DENIED);
        assert!(probe.poll(root));
    }

    #[test]
    fn only_a_transition_into_waiting_for_credentials_requires_action() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        append(root, 0, "SetLoginState: WaitingForCredentials\r\n");
        let mut probe = Probe::begin(root);
        append(root, 0, "[WaitingForCredentials] still waiting\n");
        append(root, 0, "SetLoginState: WaitingForCredentialsRetry\n");
        append(root, 0, "SetLoginState: previous=WaitingForCredentials\n");
        append(root, 0, "LastSetLoginState: WaitingForCredentials\n");
        assert!(!probe.poll(root));
        append(
            root,
            0,
            "SetLoginState: WaitingForCredentials -> WaitingForServerResponse\n",
        );
        assert!(!probe.poll(root));
        for transition in [
            "[Starting] SetLoginState: WaitingForCredentials\r\n",
            "SetLoginState(WaitingForCredentials)\n",
            "SetLoginState: WaitingForServerResponse -> WaitingForCredentials\n",
            "SetLoginState from Starting to WAITINGFORCREDENTIALS\n",
        ] {
            append(root, 0, transition);
            assert!(probe.poll(root));
            assert!(probe.poll(root));
            append(
                root,
                0,
                "[WaitingForCredentials] SetLoginState: WaitingForServerResponse\n",
            );
            assert!(!probe.poll(root));
        }
        append(root, 0, "SetLoginState: WaitingForCredentials\n");
        append(root, 0, "SetLoginState: WaitingForServerResponse\n");
        append(root, 1, CONSOLE);
        assert!(!probe.poll(root));
    }

    #[test]
    fn replacement_truncation_and_shared_files_do_not_replay_login_history() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let logs = root.join("logs");
        append(root, 0, "old\n");
        append(root, 1, &"x".repeat(200));
        let mut probe = Probe::begin(root);
        fs::rename(logs.join(LOGS[0]), logs.join("previous")).unwrap();
        append(root, 0, DENIED);
        fs::write(logs.join(LOGS[1]), CONSOLE).unwrap();
        assert!(!probe.poll(root));
        fs::hard_link(logs.join(LOGS[0]), root.join("alias")).unwrap();
        append(root, 0, DENIED);
        assert!(!probe.poll(root));
        append(root, 1, CONSOLE);
        assert!(probe.poll(root));
    }

    #[test]
    fn an_oversized_tail_and_a_different_runtime_cannot_replay_an_old_failure() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let mut probe = Probe::begin(first.path());
        append(second.path(), 0, DENIED);
        assert!(!probe.poll(second.path()));
        append(first.path(), 1, CONSOLE);
        append(first.path(), 1, &"x".repeat(LIMIT as usize));
        append(first.path(), 1, "\n");
        assert!(!probe.poll(first.path()));
        append(first.path(), 1, CONSOLE);
        assert!(probe.poll(first.path()));
    }
}
