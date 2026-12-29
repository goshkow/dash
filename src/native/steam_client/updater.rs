//! Observe the managed bootstrapper across process restarts. Never read a
//! package or a log. The caller owns the hard deadline for the entire launch.
use std::{
    collections::BTreeMap,
    fs::{self, Metadata, OpenOptions},
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const PACKAGE_PAUSE: Duration = Duration::from_secs(30);
const LOG_PAUSE: Duration = Duration::from_secs(8);
const ENTRY_LIMIT: usize = 512;

type Stamp = (u64, u64);
type Files = BTreeMap<PathBuf, Stamp>;

fn stamp(meta: &Metadata) -> Stamp {
    (meta.len(), meta.last_write_time())
}

// Directory enumeration can report an out-of-date size while Steam keeps
// the same output handle open. Query live attributes without opening for data.
fn attributes(path: &Path) -> io::Result<Metadata> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?
        .metadata()
}

// Pin each observed directory against replacement only during enumeration.
// A missing directory is empty. Access errors and junctions are unknown.
fn directory<T: Default>(
    path: &Path,
    inspect: impl FnOnce(&Metadata) -> io::Result<T>,
) -> io::Result<T> {
    let handle = match OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        other => other?,
    };
    let meta = handle.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    inspect(&meta)
}

fn package_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower
        .strip_suffix(".installed")
        .is_some_and(|s| !s.is_empty())
        || lower
            .strip_suffix(".manifest")
            .is_some_and(|s| !s.is_empty())
        || lower.split_once(".zip.").is_some_and(|(base, suffix)| {
            !base.is_empty() && !suffix.strip_prefix("vz.").unwrap_or(suffix).is_empty()
        })
}

fn scan(path: &Path, temporary: bool) -> io::Result<Files> {
    let mut files = Files::new();
    let mut matched = 0usize;
    for item in fs::read_dir(path)? {
        let item = item?;
        if !temporary && !item.file_name().to_str().is_some_and(package_name) {
            continue;
        }
        if matched == ENTRY_LIMIT {
            // Comparing two arbitrary, truncated listings can invent changes.
            return Err(io::ErrorKind::InvalidData.into());
        }
        matched += 1;
        let path = item.path();
        let meta = if temporary {
            item.metadata()?
        } else {
            if !item.file_type()?.is_file() {
                continue;
            }
            attributes(&path)?
        };
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && (meta.is_file() || temporary && meta.is_dir())
        {
            files.insert(path, stamp(&meta));
        }
    }
    Ok(files)
}

const TMP_ENTRY_LIMIT: usize = 2000;

fn scan_tmp_recursive(root: &Path, files: &mut Files, count: &mut usize) -> io::Result<()> {
    for item in fs::read_dir(root)? {
        if *count >= TMP_ENTRY_LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let item = item?;
        let path = item.path();
        let meta = item.metadata()?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            continue;
        }
        *count += 1;
        if meta.is_file() || meta.is_dir() {
            files.insert(path.clone(), stamp(&meta));
        }
        if meta.is_dir() {
            scan_tmp_recursive(&path, files, count)?;
        }
    }
    Ok(())
}

fn packages(root: &Path) -> io::Result<Files> {
    let package = root.join("package");
    directory(&package, |_| {
        let mut files = scan(&package, false)?;
        let tmp = package.join("tmp");
        directory(&tmp, |meta| {
            files.insert(tmp.clone(), stamp(meta));
            let mut count = 0usize;
            match scan_tmp_recursive(&tmp, &mut files, &mut count) {
                Ok(()) => (),
                // Large staging trees still have a directory timestamp.
                Err(e) if e.kind() == io::ErrorKind::InvalidData => (),
                Err(e) => return Err(e),
            }
            Ok(())
        })?;
        Ok(files)
    })
}

fn bootstrap(root: &Path) -> io::Result<Option<Stamp>> {
    let logs = root.join("logs");
    directory(&logs, |_| {
        match attributes(&logs.join("bootstrap_log.txt")) {
            Ok(meta)
                if meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 =>
            {
                Ok(Some(stamp(&meta)))
            }
            Ok(_) => Err(io::ErrorKind::PermissionDenied.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    })
}

// Keep the last reliable sample through sharing violations or a rename race.
fn changed<T: PartialEq>(previous: &mut Option<T>, sample: io::Result<T>) -> bool {
    let Ok(value) = sample else { return false };
    let different = previous.as_ref().is_some_and(|old| *old != value);
    *previous = Some(value);
    different
}

#[derive(Default)]
pub(super) struct Activity {
    files: Option<Files>,
    log: Option<Option<Stamp>>,
    package_progress: Option<Instant>,
    log_progress: Option<Instant>,
}

impl Activity {
    pub(super) fn begin(root: &Path) -> Self {
        let mut activity = Self::default();
        let _ = activity.observe(root);
        activity
    }

    fn observe(&mut self, root: &Path) -> io::Result<(bool, bool)> {
        if !crate::install::is_local_folder(root) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        directory(root, |_| {
            Ok((
                changed(&mut self.files, packages(root)),
                changed(&mut self.log, bootstrap(root)),
            ))
        })
    }

    pub(super) fn poll(&mut self, root: &Path, booting: bool, now: Instant) -> bool {
        let (files, log) = self.observe(root).unwrap_or_default();
        if files {
            self.package_progress = Some(now);
        }
        // A normal start also writes the log. This weaker signal is useful
        // only before ActiveProcess appears and cannot bridge a PID change.
        if !booting {
            self.log_progress = None;
        } else if log {
            self.log_progress = Some(now);
        }
        self.package_progress
            .is_some_and(|t| now.saturating_duration_since(t) < PACKAGE_PAUSE)
            || self
                .log_progress
                .is_some_and(|t| now.saturating_duration_since(t) < LOG_PAUSE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("package/tmp")).unwrap();
        fs::create_dir(dir.path().join("logs")).unwrap();
        dir
    }

    #[test]
    fn stale_files_and_a_live_process_are_not_progress() {
        let dir = fixture();
        let root = dir.path();
        for path in [
            "package/old.zip.vz.123",
            "package/tmp/old",
            "package/steam_client_win64.installed",
            "logs/bootstrap_log.txt",
        ] {
            fs::write(root.join(path), b"old").unwrap();
        }
        let mut activity = Activity::begin(root);
        fs::write(root.join("package/unrelated.part"), b"new").unwrap();
        fs::write(root.join("logs/other.txt"), b"new").unwrap();
        let now = Instant::now();
        assert!(!activity.poll(root, true, now));
        assert!(!activity.poll(root, true, now + Duration::from_secs(360)));
    }

    #[test]
    fn package_changes_bridge_pid_switches_and_expire_after_stalls() {
        use std::io::Write;

        let dir = fixture();
        let root = dir.path();
        let mut activity = Activity::begin(root);
        let now = Instant::now();
        let package = root.join("package/client.zip.vz.123");
        let mut writer = fs::File::create(&package).unwrap();
        writer.write_all(b"a").unwrap();
        assert!(activity.poll(root, true, now));
        assert!(activity.poll(root, false, now + Duration::from_secs(5)));
        assert!(!activity.poll(root, true, now + PACKAGE_PAUSE));
        writer.write_all(b"b").unwrap();
        assert!(activity.poll(root, false, now + PACKAGE_PAUSE));
        drop(writer);
        let raw = root.join("package/client.ZIP.123");
        fs::rename(&package, &raw).unwrap();
        assert!(activity.poll(root, false, now + PACKAGE_PAUSE * 2));
        fs::remove_file(raw).unwrap();
        assert!(activity.poll(root, false, now + PACKAGE_PAUSE * 3));
        assert!(!activity.poll(root, true, now + PACKAGE_PAUSE * 4));
    }

    #[test]
    fn staged_files_and_installed_timestamp_count_without_size_change() {
        let dir = fixture();
        let root = dir.path();
        let installed = root.join("package/steam_client_win64.installed");
        fs::write(&installed, b"manifest").unwrap();
        let mut activity = Activity::begin(root);
        let now = Instant::now();
        fs::write(root.join("package/tmp/staged.dll"), b"data").unwrap();
        assert!(activity.poll(root, false, now));
        OpenOptions::new()
            .write(true)
            .open(&installed)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000))
            .unwrap();
        assert!(activity.poll(root, false, now + PACKAGE_PAUSE));
        assert!(!activity.poll(root, false, now + PACKAGE_PAUSE * 2));
    }

    #[test]
    fn log_alone_requires_booting_and_recent_changes() {
        let dir = fixture();
        let root = dir.path();
        let mut activity = Activity::begin(root);
        let now = Instant::now();
        let log = root.join("logs/bootstrap_log.txt");
        fs::write(&log, b"a").unwrap();
        assert!(!activity.poll(root, false, now));
        assert!(!activity.poll(root, true, now));
        fs::write(&log, b"ab").unwrap();
        assert!(activity.poll(root, true, now));
        assert!(!activity.poll(root, true, now + LOG_PAUSE));
        fs::write(&log, b"abc").unwrap();
        assert!(activity.poll(root, true, now + LOG_PAUSE));
        assert!(!activity.poll(root, false, now + LOG_PAUSE));
    }

    #[test]
    fn redirected_package_and_log_directories_are_ignored() {
        use std::os::windows::fs::symlink_dir;

        let dir = tempfile::tempdir().unwrap();
        let other = fixture();
        for folder in ["package", "logs"] {
            if let Err(e) = symlink_dir(other.path().join(folder), dir.path().join(folder)) {
                if e.raw_os_error() == Some(1314) {
                    // This account lacks the Windows symlink privilege.
                    return;
                }
                panic!("{e}");
            }
        }
        let mut activity = Activity::begin(dir.path());
        fs::write(other.path().join("package/a.zip.123"), b"new").unwrap();
        fs::write(other.path().join("logs/bootstrap_log.txt"), b"new").unwrap();
        assert!(!activity.poll(dir.path(), true, Instant::now()));
    }

    #[test]
    fn inaccessible_samples_are_not_deletions_or_new_downloads() {
        let mut last = Some(42);
        assert!(!changed(
            &mut last,
            Err(io::ErrorKind::PermissionDenied.into())
        ));
        assert!(!changed(&mut last, Ok(42)));
        assert!(changed(&mut last, Ok(43)));
    }
}
