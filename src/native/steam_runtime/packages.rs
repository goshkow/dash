//! Share a bounded window of CDN requests. One coordinator reports only
//! verified packages and publishes them later in the original manifest order.
use super::*;
use futures_util::{stream::FuturesUnordered, StreamExt};
use reqwest::{header, StatusCode};
use std::{future::Future, time::Duration};

const WINDOW: usize = 4;

pub(super) async fn acquire<'a, F: Future<Output = Result<File, &'static str>>>(
    archives: &'a [(&'a Package, PathBuf)],
    idle: &dyn Fn() -> Result<(), &'static str>,
    progress: &dyn Fn(usize, usize),
    mut load: impl FnMut(&'a Package, &'a Path) -> F,
) -> Result<Vec<File>, &'static str> {
    let mut pending = FuturesUnordered::new();
    let mut verified = Vec::with_capacity(archives.len());
    let mut order: Vec<_> = archives.iter().collect();
    // Start the large redistributables first so they overlap small packages.
    order.sort_by_key(|(pkg, _)| std::cmp::Reverse(pkg.size));
    let mut waiting = order.into_iter();
    if !archives.is_empty() {
        progress(0, archives.len());
    }
    loop {
        while pending.len() < WINDOW {
            let Some((pkg, part)) = waiting.next() else {
                break;
            };
            idle()?;
            pending.push(load(pkg, part));
        }
        let Some(result) = pending.next().await else {
            break;
        };
        // On error the remaining futures are dropped here. Their partial
        // files stay resumable and no background writer outlives the lock.
        verified.push(result?);
        progress(verified.len(), archives.len());
    }
    Ok(verified)
}

fn open(part: &Path) -> Result<File, &'static str> {
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(part)
        .map_err(|_| DISK_FAILED)?;
    single_file(file)
}

fn single_file(file: File) -> Result<File, &'static str> {
    if crate::install::file_info(&file)
        .map_err(|_| DISK_FAILED)?
        .nNumberOfLinks
        != 1
    {
        return Err(DISK_FAILED);
    }
    Ok(file)
}

fn hash_prefix(file: &mut File, size: u64) -> Result<Sha256, &'static str> {
    file.rewind().map_err(|_| DISK_FAILED)?;
    let mut hash = Sha256::new();
    let mut buf = [0; 32 * 1024];
    let mut remaining = size;
    while remaining != 0 {
        let len = remaining.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..len]).map_err(|_| DISK_FAILED)?;
        hash.update(&buf[..len]);
        remaining -= len as u64;
    }
    Ok(hash)
}

// Different manifest names can refer to the same bytes. Probe without
// creating files or resetting partial downloads. Validate even the names
// that will be replaced, and keep the verified source pinned for extraction.
pub(super) fn verified_copy(
    dir: &Path,
    names: &[&Package],
) -> Result<Option<(PathBuf, File)>, &'static str> {
    let mut source = None;
    for pkg in names {
        let path = dir.join(&pkg.file);
        let file = match File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(DISK_FAILED),
        };
        let mut file = single_file(file)?;
        if source.is_none()
            && file.metadata().map_err(|_| DISK_FAILED)?.len() == pkg.size
            && hex_lower(&hash_prefix(&mut file, pkg.size)?.finalize()) == pkg.sha256
        {
            source = Some((path, file));
        }
    }
    Ok(source)
}

// Pin from the drive down so a directory swap cannot redirect a read or
// publication through a junction. Attribute-only handles don't deny renames.
fn pin_cache(dir: &Path) -> Option<Vec<File>> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
    };
    if !crate::install::is_local_folder(dir) {
        return None;
    }
    let mut guards = Vec::new();
    for path in dir
        .ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .skip(1)
    {
        let guard = File::options()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        let meta = guard.metadata().ok()?;
        if !meta.is_dir() || meta.file_attributes() & REPARSE_POINT != 0 {
            return None;
        }
        guards.push(guard);
    }
    Some(guards)
}

// Only the new manifest selects the transport bytes (zipvz/sha2vz for VZip).
// Treat the old directory as read-only, even for an invalid or partial file.
pub(super) fn reuse_archive(old_root: &Path, destination: &Path, pkg: &Package) -> Option<File> {
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_WRITE};
    let dir = destination.parent()?;
    if !wire::archive_name(&pkg.file)
        || destination.file_name()? != std::ffi::OsStr::new(&pkg.file)
        || !(1..=MAX_PACKAGE_BYTES).contains(&pkg.size)
        || !matches!(fs::symlink_metadata(destination), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    {
        return None;
    }
    let old = old_root.join("package");
    let _old_dirs = pin_cache(&old)?;
    let _new_dirs = pin_cache(dir)?;
    if dir
        .canonicalize()
        .ok()?
        .starts_with(old_root.canonicalize().ok()?)
    {
        return None;
    }
    let (_, mut source) = verified_copy(&old, &[pkg]).ok()??;
    source.rewind().ok()?;
    // Keep an exclusive handle and operate on it directly, even on failure.
    // A concurrent partial download always wins the no-replace rename.
    let mut copy = tempfile::Builder::new()
        .disable_cleanup(true)
        .make_in(dir, |path| {
            File::options()
                .create_new(true)
                .write(true)
                .access_mode(FILE_GENERIC_WRITE | DELETE)
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
        })
        .ok()?
        .into_file();
    if std::io::copy(&mut source, &mut copy).ok() != Some(pkg.size)
        || copy.sync_all().is_err()
        || crate::install::rename_open(&copy, destination).is_err()
    {
        let _ = crate::install::discard_open(&copy);
        return None;
    }
    drop(copy);
    // Recheck the published bytes under the read-only handle we return.
    // Extraction opens the file by name while this handle blocks writers.
    let (_, pinned) = verified_copy(dir, &[pkg]).ok()??;
    Some(pinned)
}

// Hash the actual saved prefix. A full cached package can skip the network
// only when it matches the current manifest, including after a crash.
fn prefix(file: &mut File, pkg: &Package) -> Result<(u64, Sha256), &'static str> {
    let size = file.metadata().map_err(|_| DISK_FAILED)?.len();
    if size != 0 && size <= pkg.size {
        let hash = hash_prefix(file, size)?;
        if size < pkg.size || hex_lower(&hash.clone().finalize()) == pkg.sha256 {
            return Ok((size, hash));
        }
    }
    reset(file)?;
    Ok((0, Sha256::new()))
}

fn reset(file: &mut File) -> Result<(), &'static str> {
    file.set_len(0)
        .and_then(|_| file.rewind())
        .map_err(|_| DISK_FAILED)
}

fn response_offset(
    status: StatusCode,
    range: Option<&str>,
    offset: u64,
    size: u64,
) -> Result<u64, &'static str> {
    match status {
        // The CDN can ignore Range. Use this complete response from zero.
        StatusCode::OK => Ok(0),
        StatusCode::PARTIAL_CONTENT
            if offset > 0
                && range.is_some_and(|s| s == format!("bytes {offset}-{}/{size}", size - 1)) =>
        {
            Ok(offset)
        }
        StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE => Err(VERIFY_FAILED),
        _ => Err(DOWNLOAD_FAILED),
    }
}

// All requests run on the coordinator's thread. Track an absolute cursor per
// archive so an ignored Range or a retried chunk cannot inflate the total.
struct Transfer<'a> {
    total: u64,
    present: std::cell::Cell<u64>,
    last: std::cell::Cell<Option<std::time::Instant>>,
    publish: &'a dyn Fn(SetupProgress),
}

impl Transfer<'_> {
    fn cursor(&self, size: u64) -> impl Fn(u64) + '_ {
        let previous = std::cell::Cell::new(0);
        move |n| {
            let n = n.min(size);
            let old = previous.replace(n);
            if n == old {
                return;
            }
            let present = self.present.get() - old + n;
            self.present.set(present);
            let now = std::time::Instant::now();
            if n == size
                || n < old
                || self
                    .last
                    .get()
                    .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(150))
            {
                self.last.set(Some(now));
                (self.publish)(SetupProgress::Bytes(present, self.total));
            }
        }
    }
}

pub(super) async fn fetch(
    client: &reqwest::Client,
    archives: &[(&Package, PathBuf)],
    idle: &dyn Fn() -> Result<(), &'static str>,
    pkg_progress: &dyn Fn(usize, usize),
    publish: &dyn Fn(SetupProgress),
) -> Result<Vec<File>, &'static str> {
    let total = archives
        .iter()
        .try_fold(0_u64, |sum, (p, _)| sum.checked_add(p.size))
        .ok_or(MANIFEST_FAILED)?;
    let transfer = Transfer {
        total,
        present: Default::default(),
        last: Default::default(),
        publish,
    };
    if total > 0 {
        publish(SetupProgress::Bytes(0, total));
    }
    acquire(archives, idle, pkg_progress, |pkg, path| {
        let cursor = transfer.cursor(pkg.size);
        async move {
            download(client, pkg, path, idle, &cursor)
                .await
                .inspect_err(|error| {
                    #[cfg(not(test))]
                    super::super::log(&format!(
                        "Steam runtime package ({} bytes) failed, {error}",
                        pkg.size
                    ));
                    #[cfg(test)]
                    eprintln!("Steam runtime package ({} bytes) failed, {error}", pkg.size);
                })
        }
    })
    .await
}

async fn download(
    client: &reqwest::Client,
    pkg: &Package,
    path: &Path,
    idle: &dyn Fn() -> Result<(), &'static str>,
    report: &dyn Fn(u64),
) -> Result<File, &'static str> {
    let mut file = open(path)?;
    for attempt in 0..3 {
        idle()?;
        match once(client, pkg, &mut file, idle, report).await {
            Ok(()) => {
                report(pkg.size);
                return Ok(file);
            }
            Err(error) => {
                if error == VERIFY_FAILED {
                    // A stale or corrupted prefix must not poison later runs.
                    reset(&mut file)?;
                    report(0);
                }
                if attempt == 2 || !matches!(error, DOWNLOAD_FAILED | VERIFY_FAILED) {
                    return Err(error);
                }
                tokio::time::sleep(Duration::from_millis(300 << attempt)).await;
            }
        }
    }
    Err(DOWNLOAD_FAILED)
}

// A process snapshot is expensive relative to a network chunk. The archive
// handle denies other writers until publication, which rechecks independently.
fn check_stream_idle(
    last: &mut Option<Instant>,
    now: Instant,
    idle: &dyn Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    if last.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(100)) {
        idle()?;
        *last = Some(now);
    }
    Ok(())
}

async fn once(
    client: &reqwest::Client,
    pkg: &Package,
    file: &mut File,
    idle: &dyn Fn() -> Result<(), &'static str>,
    report: &dyn Fn(u64),
) -> Result<(), &'static str> {
    let (offset, mut hash) = prefix(file, pkg)?;
    report(offset);
    if offset == pkg.size {
        return Ok(());
    }
    let mut request = client
        .get(format!("{CDN_BASE}{}", pkg.file))
        .header(header::ACCEPT_ENCODING, "identity");
    if offset > 0 {
        request = request.header(header::RANGE, format!("bytes={offset}-"));
    }
    let mut response = request.send().await.map_err(|_| DOWNLOAD_FAILED)?;
    let mut total = response_offset(
        response.status(),
        response
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok()),
        offset,
        pkg.size,
    )?;
    let mut last_check = None;
    if total != offset {
        check_stream_idle(&mut last_check, Instant::now(), idle)?;
        reset(file)?;
        report(0);
        hash = Sha256::new();
    }
    while let Some(bytes) = response.chunk().await.map_err(|_| DOWNLOAD_FAILED)? {
        check_stream_idle(&mut last_check, Instant::now(), idle)?;
        total = total.saturating_add(bytes.len() as u64);
        if total > pkg.size {
            return Err(VERIFY_FAILED);
        }
        file.write_all(&bytes).map_err(|_| DISK_FAILED)?;
        hash.update(&bytes);
        // The last byte is committed only after flush and digest verification.
        if total < pkg.size {
            report(total);
        }
    }
    file.flush().map_err(|_| DISK_FAILED)?;
    if total < pkg.size {
        return Err(DOWNLOAD_FAILED);
    }
    if hex_lower(&hash.finalize()) != pkg.sha256 {
        return Err(VERIFY_FAILED);
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn cached(path: &Path, pkg: &Package) -> Result<Option<File>, &'static str> {
    if !path.try_exists().map_err(|_| DISK_FAILED)? {
        return Ok(None);
    }
    let mut file = open(path)?;
    if prefix(&mut file, pkg)?.0 == pkg.size {
        return Ok(Some(file));
    }
    drop(file);
    fs::remove_file(path).map_err(|_| DISK_FAILED)?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn streaming_checks_first_write_and_detects_a_new_writer_without_scanning_every_chunk() {
        let start = Instant::now();
        let mut last = None;
        let calls = Cell::new(0);
        let probe = || {
            calls.set(calls.get() + 1);
            if calls.get() == 1 { Ok(()) } else { Err(BUSY) }
        };
        for ms in 0..100 {
            check_stream_idle(&mut last, start + Duration::from_millis(ms), &probe).unwrap();
        }
        assert_eq!(calls.get(), 1);
        let later = start + Duration::from_millis(100);
        assert_eq!(check_stream_idle(&mut last, later, &probe), Err(BUSY));
        assert_eq!(calls.get(), 2);
        assert_eq!(last, Some(start));
    }

    #[test]
    fn concurrent_resume_reports_each_byte_once_and_rolls_back_rejected_ranges() {
        let events = RefCell::new(Vec::new());
        let push = |stage| events.borrow_mut().push(stage);
        let meter = Transfer {
            total: 130,
            present: Cell::new(0),
            last: Cell::new(None),
            publish: &push,
        };
        let large = meter.cursor(100);
        let small = meter.cursor(30);
        large(70);
        small(12);
        large(70);
        assert_eq!(meter.present.get(), 82);
        small(30);
        large(0);
        large(75);
        large(100);
        let events = events.borrow();
        assert_eq!(events[0], SetupProgress::Bytes(70, 130));
        assert!(events.contains(&SetupProgress::Bytes(100, 130)));
        assert!(events.contains(&SetupProgress::Bytes(30, 130)));
        assert_eq!(events.last(), Some(&SetupProgress::Bytes(130, 130)));
    }

    #[test]
    fn cached_package_finishes_byte_stage_without_a_network_request() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"ready";
        let pkg = package(data);
        let path = dir.path().join("cached");
        fs::write(&path, data).unwrap();
        let events = RefCell::new(Vec::new());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:1").unwrap())
            .build()
            .unwrap();
        let files = rt
            .block_on(fetch(
                &client,
                &[(&pkg, path)],
                &|| Ok(()),
                &|_, _| {},
                &|event| events.borrow_mut().push(event),
            ))
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(
            *events.borrow(),
            vec![SetupProgress::Bytes(0, 5), SetupProgress::Bytes(5, 5)]
        );
    }

    fn package(bytes: &[u8]) -> Package {
        Package {
            name: "test".into(),
            file: "test.zip".into(),
            size: bytes.len() as u64,
            sha256: hex_lower(&Sha256::digest(bytes)),
        }
    }

    #[test]
    fn reuse_archive_pins_a_separate_copy_of_the_selected_vzip() {
        let data = b"VZa selected transport bytes zv";
        let manifest = format!(
            r#""win64" {{ "version" "7" "steam_win64" {{ "steamrow" {{
            "file" "steam.zip.{}" "size" "100" "sha2" "{}"
            "zipvz" "steam.zip.vz.{}_{}" "sha2vz" "{}" }} }} }}"#,
            "a".repeat(40),
            "c".repeat(64),
            "b".repeat(40),
            data.len(),
            hex_lower(&Sha256::digest(data))
        );
        let pkg = &wire::packages(&manifest).unwrap().1[0];
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        fs::create_dir(old.path().join("package")).unwrap();
        let source = old.path().join("package").join(&pkg.file);
        let dest = new.path().join(&pkg.file);
        fs::write(&source, data).unwrap();
        let mut pinned = reuse_archive(old.path(), &dest, pkg).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert!(pinned.write_all(b"tamper").is_err());
        assert!(fs::write(&dest, b"tamper").is_err());
        assert!(fs::remove_file(&dest).is_err());
        assert_eq!(fs::read(&source).unwrap(), data);
        assert_eq!(
            crate::install::file_info(&pinned).unwrap().nNumberOfLinks,
            1
        );
        drop(pinned);
        fs::write(&dest, b"changed").unwrap();
        assert_eq!(fs::read(&source).unwrap(), data);
    }

    #[test]
    fn reuse_archive_preserves_partial_downloads_and_rejects_bad_sources() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let cache = old.path().join("package");
        fs::create_dir(&cache).unwrap();
        let mut pkg = package(b"ready");
        pkg.file = format!("test.zip.{}", "a".repeat(40));
        let source = cache.join(&pkg.file);
        let dest = new.path().join(&pkg.file);
        for bytes in [b"wrong".as_slice(), b"shorter", b"r"] {
            fs::write(&source, bytes).unwrap();
            assert!(reuse_archive(old.path(), &dest, &pkg).is_none());
            assert_eq!(fs::read(&source).unwrap(), bytes);
            assert!(!dest.exists());
        }
        fs::write(&source, b"ready").unwrap();
        fs::write(&dest, b"re").unwrap();
        assert!(reuse_archive(old.path(), &dest, &pkg).is_none());
        assert_eq!(fs::read(&dest).unwrap(), b"re");
        fs::remove_file(&dest).unwrap();
        assert!(reuse_archive(old.path(), &dest.with_file_name("other"), &pkg).is_none());
        let alias = new.path().join("alias");
        if std::os::windows::fs::symlink_dir(old.path(), &alias).is_ok() {
            assert!(reuse_archive(&alias, &dest, &pkg).is_none());
        }
        fs::hard_link(&source, old.path().join("shared")).unwrap();
        assert!(reuse_archive(old.path(), &dest, &pkg).is_none());
        assert_eq!(fs::read(&source).unwrap(), b"ready");
        assert!(!dest.exists());
    }

    #[test]
    fn scheduler_refills_free_slots_and_reports_verified_packages_only() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = package(b"x");
        let archives = (0..WINDOW + 3)
            .map(|i| (&pkg, dir.path().join(i.to_string())))
            .collect::<Vec<_>>();
        let in_flight = Cell::new(0);
        let peak = Cell::new(0);
        let reports = RefCell::new(Vec::new());
        let gate = tokio::sync::Notify::new();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let held = rt.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(2),
                acquire(
                    &archives,
                    &|| Ok(()),
                    &|n, total| reports.borrow_mut().push((n, total)),
                    |pkg, path| {
                        let (in_flight, peak, gate) = (&in_flight, &peak, &gate);
                        async move {
                            let slot: usize =
                                path.file_name().unwrap().to_str().unwrap().parse().unwrap();
                            in_flight.set(in_flight.get() + 1);
                            peak.set(peak.get().max(in_flight.get()));
                            if slot == 0 {
                                gate.notified().await;
                            }
                            if slot == WINDOW {
                                gate.notify_one();
                            }
                            tokio::task::yield_now().await;
                            in_flight.set(in_flight.get() - 1);
                            let mut file = open(path)?;
                            file.write_all(b"x").unwrap();
                            assert_eq!(prefix(&mut file, pkg)?.0, 1);
                            Ok(file)
                        }
                    },
                ),
            )
            .await
            .unwrap()
            .unwrap()
        });
        assert_eq!(peak.get(), WINDOW);
        assert_eq!(held.len(), archives.len());
        assert_eq!(
            *reports.borrow(),
            (0..=archives.len())
                .map(|n| (n, archives.len()))
                .collect::<Vec<_>>()
        );
        assert!(fs::write(&archives[0].1, b"tamper").is_err());
    }

    #[test]
    fn scheduler_failure_drops_the_other_writers_and_does_not_count_a_failure() {
        let pkg = package(b"abc");
        let dir = tempfile::tempdir().unwrap();
        let archives = (0..8)
            .map(|i| (&pkg, dir.path().join(i.to_string())))
            .collect::<Vec<_>>();
        let done = Cell::new(0);
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let result = rt.block_on(acquire(
            &archives,
            &|| Ok(()),
            &|n, _| done.set(n),
            |_, path| async move {
                let file = open(path)?;
                match path.file_name().unwrap().to_str().unwrap() {
                    "0" => Ok(file),
                    "1" => Err(VERIFY_FAILED),
                    _ => std::future::pending().await,
                }
            },
        ));
        assert_eq!(result.unwrap_err(), VERIFY_FAILED);
        assert_eq!(done.get(), 1);
        assert!(!archives[WINDOW + 1].1.exists());
        for (_, path) in &archives {
            fs::write(path, b"retry").unwrap();
        }
    }

    #[test]
    fn interrupted_package_rehashes_the_prefix_and_accepts_only_the_exact_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("archive.part");
        let pkg = package(b"abcdefgh");
        fs::write(&path, b"abc").unwrap();
        let mut file = open(&path).unwrap();
        let (offset, mut hash) = prefix(&mut file, &pkg).unwrap();
        assert_eq!(offset, 3);
        assert_eq!(
            response_offset(StatusCode::PARTIAL_CONTENT, Some("bytes 3-7/8"), offset, 8),
            Ok(3)
        );
        for range in [
            None,
            Some("bytes 2-7/8"),
            Some("bytes 3-7/9"),
            Some("bytes 3-6/8"),
        ] {
            assert_eq!(
                response_offset(StatusCode::PARTIAL_CONTENT, range, offset, 8),
                Err(VERIFY_FAILED)
            );
        }
        assert_eq!(response_offset(StatusCode::OK, None, offset, 8), Ok(0));
        assert_eq!(
            response_offset(StatusCode::RANGE_NOT_SATISFIABLE, None, offset, 8),
            Err(VERIFY_FAILED)
        );
        file.write_all(b"defgh").unwrap();
        hash.update(b"defgh");
        assert_eq!(hex_lower(&hash.finalize()), pkg.sha256);
        assert_eq!(prefix(&mut file, &pkg).unwrap().0, pkg.size);
        file.rewind().unwrap();
        file.write_all(b"X").unwrap();
        assert_eq!(prefix(&mut file, &pkg).unwrap().0, 0);
        assert_eq!(file.metadata().unwrap().len(), 0);
    }

    #[test]
    fn shared_part_is_never_modified_and_the_setup_lock_survives_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("steam-runtime");
        let guard = setup_lock(&root).unwrap();
        let probe = File::options()
            .read(true)
            .write(true)
            .open(dir.path().join(".steam-runtime.lock"))
            .unwrap();
        assert!(probe.try_lock().is_err());
        drop(guard);
        probe.try_lock().unwrap();
        let old = dir.path().join("live");
        let part = dir.path().join("archive.part");
        fs::write(&old, b"saved").unwrap();
        fs::hard_link(&old, &part).unwrap();
        assert_eq!(open(&part).unwrap_err(), DISK_FAILED);
        assert_eq!(fs::read(old).unwrap(), b"saved");
    }
}
