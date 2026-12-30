//! Read-only checks for the managed client's activity and Steam Cloud logs.

pub(super) fn explicitly_zero(key: &str, value: &str) -> bool {
    match crate::native::registry(key, value, true) {
        Some(v) => v.starts_with(&[0, 0]),
        None => {
            // Fresh Steam installs may not have written RunningAppID yet; treat
            // ERROR_FILE_NOT_FOUND as 0 (no game running).
            registry_value_missing(key, value)
        }
    }
}

#[cfg(any(test, not(feature = "previews")))]
fn registry_value_missing(key: &str, value: &str) -> bool {
    use windows_sys::Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let mut handle = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut handle,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return true;
    }
    if status != 0 {
        return false;
    }
    let mut bytes = 0u32;
    let code = unsafe {
        RegQueryValueExW(
            handle,
            wide(value).as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut bytes,
        )
    };
    unsafe { RegCloseKey(handle) };
    code == ERROR_FILE_NOT_FOUND
}

#[cfg(all(not(test), feature = "previews"))]
fn registry_value_missing(_key: &str, _value: &str) -> bool {
    true
}

// Unknown work, including a download, another game or a restart, leaves
// the managed client's return to idle unconfirmed.
#[cfg(test)]
fn single_game_finished(content: &str, id: u32) -> bool {
    content_finished(content, Some(id), true)
}

pub(super) fn content_finished(content: &str, game: Option<u32>, boot: bool) -> bool {
    let id = game.unwrap_or_default();
    enum Phase {
        Start,
        Boot,
        Running,
        Disabling,
        Disabled,
        Enabling,
        Done,
    }
    let running = format!("AppID {id} state changed : Fully Installed,App Running,");
    let disabled = format!("{running}Updated Disabled by app,");
    let disable = format!("App {id} updates disabled for 300 seconds (until ");
    let enable = format!("App {id} updates now enabled");
    let is_disable = |event: &str| {
        event
            .strip_prefix(&disable)
            .and_then(|date| date.strip_suffix(')'))
            .is_some_and(|date| {
                chrono::NaiveDateTime::parse_from_str(date, "%a %b %e %T %Y").is_ok()
            })
    };
    let done = format!("AppID {id} state changed : Fully Installed,");
    let target_tag = format!("AppID {id} ");
    let target_app = format!("App {id} ");
    let mut phase = if boot { Phase::Start } else { Phase::Boot };
    for line in content.lines().filter(|l| !l.trim().is_empty()) {
        let Some((_, event)) = line.split_once("] ") else {
            return false;
        };
        // Ignore unrelated apps, workshop checks, and background library chatter
        // as long as no download/update/verify work is active for another app.
        let is_target = event.starts_with(&target_tag) || event.starts_with(&target_app);
        if game.is_some()
            && !is_target
            && !event.starts_with("Client version: ")
            && !event.starts_with("Loaded Steam library folders configuration: ")
            && !event.starts_with("Triggered async write of Steam library folders configuration (")
            && !(event.starts_with("Loaded ") && event.contains(" apps from install folder "))
        {
            if event.contains("App Running")
                || event.contains("Update Running")
                || event.contains("Update Required")
                || event.contains("updates disabled")
                || event.contains("updates now enabled")
                || event.contains("Download")
                || event.contains("Staging")
                || event.contains("Validating")
                || event.contains("state changed :")
            {
                return false;
            }
            continue;
        }
        phase = match phase {
            Phase::Start if event.starts_with("Client version: ") => Phase::Boot,
            Phase::Boot
                if boot
                    && (event.starts_with("Loaded Steam library folders configuration: ")
                        || event.starts_with("Loaded ")
                            && event.contains(" apps from install folder ")
                        || event.starts_with(
                            "Triggered async write of Steam library folders configuration (",
                        )) =>
            {
                Phase::Boot
            }
            // Steam repeats App Running when the game releases its update pause.
            // Only a complete, same-app pause can account for that second record.
            Phase::Boot | Phase::Enabling if game.is_some() && event == running => Phase::Running,
            Phase::Running if is_disable(event) => Phase::Disabling,
            Phase::Disabling if event == disabled => Phase::Disabled,
            Phase::Disabled if is_disable(event) => Phase::Disabled,
            Phase::Disabled if event == enable => Phase::Enabling,
            Phase::Running if event == done => Phase::Done,
            _ => return false,
        };
    }
    if game.is_some() {
        matches!(phase, Phase::Done)
    } else {
        boot && matches!(phase, Phase::Boot)
    }
}

// The hand-off checkpoint can land in the middle of Steam's library scan.
// Only an Eval complete for that same app can close an observed evaluation.
// A second launch, transfer, conflict or unfinished scan fails closed.
fn launch_records(cloud: &str, id: u32, direct: bool) -> Option<&str> {
    let launch = format!("[AppID {id}] Starting sync (AC Launch,down,)");
    let exit = format!("[AppID {id}] Starting sync (up,AC Exit,)");
    let mut evaluating = None;
    let mut quota = false;
    // The first game can become launchable in the middle of the client's
    // initial roaming-config download, before the library scan.
    let mut roaming = 0u8;
    let mut rest = cloud;
    while !rest.is_empty() {
        let current = rest;
        let (line, next) = rest.split_once('\n')?;
        rest = next;
        if line.trim().is_empty() {
            continue;
        }
        let (_, event) = line.trim_end_matches('\r').split_once("] ")?;
        match event {
            "[AppID 7] Starting sync (down,)" if roaming == 0 => {
                roaming = 1;
                continue;
            }
            _ if roaming <= 1
                && evaluating.is_none()
                && event
                    .starts_with("[AppID 7] Currently already synced to global change number ")
                && event.ends_with("should be nothing to download") =>
            {
                roaming = 1;
                continue;
            }
            "[AppID 7] Download complete in build list" if roaming <= 1 => {
                roaming = 2;
                continue;
            }
            "[AppID 7] Successfully synced to ChangeNumber 0" if matches!(roaming, 0 | 2) => {
                roaming = 3;
                continue;
            }
            "[Roaming Config] OnRemoteStorageSyncedClient() - result OK"
                if matches!(roaming, 0 | 3) =>
            {
                roaming = 4;
                continue;
            }
            _ if (1..=3).contains(&roaming) => return None,
            _ => {}
        }
        if event == launch || direct && event == exit {
            return (evaluating.is_none() && !quota).then_some(current);
        }
        if event == "[Roaming Config] PerformSyncCloud - all sync'd up" {
            continue;
        }
        let (app, event) = event.strip_prefix("[AppID ")?.split_once("] ")?;
        let app = app.parse::<u32>().ok()?;
        match event {
            "Starting sync (Get App Quota Usage,)" if app == 760 && !quota => quota = true,
            "GetAppQuotaUsage - Success" if app == 760 => quota = false,
            "Starting sync (eval,)" if evaluating.is_none() => evaluating = Some(app),
            "Eval complete" if evaluating.is_none_or(|active| active == app) => evaluating = None,
            _ if cache_record(event) => (),
            _ if evaluating.is_none_or(|active| active == app)
                && (event.starts_with("AutoCloud checking local state for user ")
                    || event.starts_with("File is in sync ")
                    || event.starts_with("Currently already synced to global change number ")
                        && event.ends_with("should be nothing to download")
                    || event.starts_with("Need to sync from local change number ")
                        && event.ends_with("but not attempting now")) =>
            {
                evaluating = Some(app)
            }
            _ => return None,
        }
    }
    // The empty suffix represents an idle scan, never a finished transfer.
    (evaluating.is_none() && !quota && !matches!(roaming, 1..=3)).then_some("")
}

pub(super) fn idle_scan(cloud: &str, id: u32) -> bool {
    !cloud.contains(&format!("[AppID {id}] ")) && launch_records(cloud, id, true) == Some("")
}

fn cache_record(event: &str) -> bool {
    event.starts_with("YldWriteCacheDirectoryToFile - saved to '")
        || event.starts_with("YldWriteCacheDirectoryToFile - empty vector, deleting '")
}

#[cfg(test)]
fn synced(cloud: &str, id: u32) -> bool {
    transfer_finished(cloud, id, false)
}

// Steam observes an independently started game after its process appears. It
// may emit only AC Exit. This proves an idle uploader, NOT a pre-game download
// or a full AutoCloud backup. Production also requires the app's complete,
// matching content lifecycle and a live, exclusively owned client handle.
pub(super) fn transfer_finished(cloud: &str, id: u32, direct: bool) -> bool {
    let Some(cloud) = launch_records(cloud, id, direct) else {
        return false;
    };
    let tag = format!("[AppID {id}] ");
    let mut phase = 0;
    let mut exit_only = false;
    let mut scanning = false;
    let mut missing_launch = false;
    // File names are borrowed from the bounded, temporary log slice. Never
    // open them, copy them to telemetry or keep them beyond this read.
    let mut pending = std::collections::BTreeMap::new();
    let mut batch = false;
    for line in cloud.lines().filter(|l| !l.trim().is_empty()) {
        let Some((_, event)) = line.split_once("] ") else {
            return false;
        };
        if event == "[Roaming Config] PerformSyncCloud - all sync'd up" {
            continue;
        }
        // A cache write from the preceding library scan can land after
        // AC Launch. It is local bookkeeping, never a successful sync.
        if phase == 1
            && event
                .strip_prefix("[AppID ")
                .and_then(|v| v.split_once("] "))
                .is_some_and(|(app, row)| app.parse::<u32>().is_ok() && cache_record(row))
        {
            continue;
        }
        let Some(event) = event.strip_prefix(&tag) else {
            // Allow background AppID 7 roaming-config sync lines (not eval/transfers)
            // and cache writes from other apps while waiting for upload completion.
            if phase > 0
                && ((phase == 1 && event.starts_with("[AppID 7] ") && !event.contains("Starting sync"))
                    || (event.starts_with("[Roaming Config] ")
                        && event.contains("all sync'd up"))
                    || (phase == 1
                        && event
                            .strip_prefix("[AppID ")
                            .and_then(|v| v.split_once("] "))
                            .is_some_and(|(app, row)| {
                                app.parse::<u32>().is_ok() && cache_record(row)
                            })))
            {
                continue;
            }
            return false;
        };
        match event {
            "Starting sync (AC Launch,down,)" if phase == 0 => phase = 1,
            "Starting sync (up,AC Exit,)" if phase == 1 => phase = 2,
            "Starting sync (up,AC Exit,)" if direct && phase == 0 => {
                exit_only = true;
                phase = 2;
            }
            "Running AutoCloud on exit. Looking for new and updated files"
                if phase == 2 && !scanning => scanning = true,
            "    No launch record found. Skipping looking for files added/removed while the game was running"
                if exit_only && scanning && !missing_launch => missing_launch = true,
            "AutoCloud complete" if phase == 2 => scanning = false,
            "Upload complete in build list" if phase == 2 && !batch && pending.is_empty() => {
                phase = 3
            }
            "Upload complete, result OK" if phase == 2 && batch && pending.is_empty() => phase = 3,
            _ if phase == 2 && !batch && event.starts_with("Need to upload file ") => {
                let name = &event["Need to upload file ".len()..];
                if name.is_empty() || pending.insert(name, false).is_some() {
                    return false;
                }
            }
            _ if phase == 2 && event.starts_with("Need to delete file ") => {}
            _ if phase == 2 && event.starts_with("Delete OK for file ") => {}
            _ if phase == 2 && event.starts_with("Skipping unreferenced file ") => {}
            _ if phase == 2 && !batch && !pending.is_empty() && upload_batch(event) => {
                batch = true;
            }
            _ if phase == 2 && batch && event.starts_with("HTTP upload for file '") => {
                let Some((name, detail)) =
                    event["HTTP upload for file '".len()..].rsplit_once("' ")
                else {
                    return false;
                };
                let Some(started) = pending.get_mut(name) else {
                    return false;
                };
                match detail {
                    "beginning . . ." if !*started => *started = true,
                    _ if *started
                        && detail.starts_with("(offset=")
                        && detail.contains(") to (")
                        && detail.ends_with(" - success.") =>
                    {
                        ()
                    }
                    _ => return false,
                }
            }
            _ if phase == 2 && batch && event.starts_with("Upload OK for file ") => {
                if pending.remove(&event["Upload OK for file ".len()..]) != Some(true) {
                    return false;
                }
            }
            "Download complete in build list" | "AutoCloud done. Watching 0 files"
                if phase == 1 =>
            {
                ()
            }
            "Running AutoCloud on launch. Looking for existing files to watch:" if phase == 1 => (),
            _ if phase == 1
                && (event.starts_with("AutoCloud checking local state for user ")
                    || event.starts_with("Successfully synced to ChangeNumber ")
                    || event.starts_with("AutoCloud done. Watching ")) =>
            {
                ()
            }
            _ if (1..=2).contains(&phase)
                && event.starts_with("Currently already synced to global change number ")
                && event.ends_with("should be nothing to download") =>
            {
                ()
            }
            _ if phase > 0 && event.starts_with("YldWriteCacheDirectoryToFile - saved to '") => (),
            _ => return false,
        }
    }
    phase == 3 && !scanning
}

fn upload_batch(event: &str) -> bool {
    let Some((id, change)) = event
        .strip_prefix("Upload batch initiated, ID: ")
        .and_then(|v| v.split_once(", ChangeNumber: "))
    else {
        return false;
    };
    let Some((change, build)) = change.split_once(", App Build ID: ") else {
        return false;
    };
    [id, change, build].iter().all(|v| v.parse::<u64>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::super::{
        managed_cloud::{Progress, Watch},
        startup::Checkpoint,
    };
    use super::*;
    use std::{fs, io::Write, path::Path, sync::Arc};
    const LAUNCH: &str = "[t] [AppID 42] Starting sync (AC Launch,down,)\n";
    const EXIT: &str = "[t] [AppID 42] Starting sync (up,AC Exit,)\n";
    const UPLOADED: &str = "[t] [AppID 42] Upload complete in build list\n";
    const CONTENT: &str = "\r\n[t] Client version: 123\r\n[t] Loaded 12 apps from install folder \"C:\\games\"\r\n[t] AppID 42 state changed : Fully Installed,App Running,\r\n[t] AppID 42 state changed : Fully Installed,\r\n";

    fn fixture() -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        let logs = temp.path().join("logs");
        fs::create_dir(&logs).unwrap();
        fs::write(logs.join("content_log.txt"), "").unwrap();
        fs::write(logs.join("cloud_log.txt"), "").unwrap();
        temp
    }

    fn append(root: &Path, log: &str, data: &str) {
        fs::OpenOptions::new()
            .append(true)
            .open(root.join("logs").join(log))
            .unwrap()
            .write_all(data.as_bytes())
            .unwrap();
    }

    fn watch(root: &Path, app: u32) -> Arc<Watch> {
        let mut client = super::super::tests::test_client(app);
        client.exe = root.join("steam.exe");
        Watch::capture(&client, 42, true, None)
    }

    fn running_and_returned() -> &'static str {
        &CONTENT[CONTENT.find("[t] AppID").unwrap()..]
    }

    fn confirm(game: &Watch, peers: &[Arc<Watch>], silence: bool) {
        use futures_util::FutureExt;
        use std::time::Duration;
        let mut progress = Progress::default();
        let sample = |p: &mut Progress, t| {
            game.sample(p, peers, Duration::from_secs(t), |_, _| {
                assert!(silence, "an observed upload must never query quota");
                std::future::ready(true)
            })
            .now_or_never()
            .unwrap()
        };
        assert!(!sample(&mut progress, 2));
        if silence {
            assert!(!sample(&mut progress, 8));
        }
        assert!(sample(&mut progress, if silence { 10 } else { 4 }));
    }

    #[test]
    fn quiet_round_replay_needs_new_records_and_a_clean_reread() {
        let temp = fixture();
        let root = temp.path();
        let first = watch(root, 42);
        append(root, "content_log.txt", running_and_returned());
        confirm(&first, &[], true);
        let second = watch(root, 42);
        assert!(first.verified(&[]));
        assert!(!second.verified(&[]));
        append(root, "content_log.txt", running_and_returned());
        append(root, "cloud_log.txt", &format!("{EXIT}{UPLOADED}"));
        confirm(&second, &[], false);
        assert!(second.verified(&[]));
        append(root, "cloud_log.txt", "[t] [AppID 42] Conflict\n");
        assert!(!second.verified(&[]));
    }

    #[test]
    fn quiet_round_concurrent_games_need_both_results_in_either_order() {
        for reverse in [true, false] {
            let temp = fixture();
            let root = temp.path();
            let first = watch(root, 42);
            let running = running_and_returned();
            let (begin, end) = running.split_at(running.find('\n').unwrap() + 1);
            append(root, "content_log.txt", begin);
            let second = watch(root, 43);
            append(root, "content_log.txt", &begin.replace("42", "43"));
            let order = if reverse {
                [second, first]
            } else {
                [first, second]
            };
            let verified = || {
                order.iter().enumerate().all(|(index, game)| {
                    game.verified(std::slice::from_ref(&order[1 - index]))
                })
            };
            for (index, game) in order.iter().enumerate() {
                let app = game.app.to_string();
                append(root, "content_log.txt", &end.replace("42", &app));
                append(
                    root,
                    "cloud_log.txt",
                    &format!("{EXIT}{UPLOADED}").replace("42", &app),
                );
                assert!(!verified());
                confirm(game, std::slice::from_ref(&order[1 - index]), false);
                assert_eq!(verified(), index == 1);
            }
        }
    }

    #[test]
    fn quiet_round_silence_requires_quota_and_a_clean_reread() {
        use futures_util::FutureExt;
        use std::{cell::Cell, time::Duration};
        for late in [false, true] {
            let temp = fixture();
            let root = temp.path();
            let game = watch(root, 42);
            append(root, "content_log.txt", running_and_returned());
            let mut progress = Progress::default();
            let count = Cell::new(0);
            let check = |owner, app| {
                assert_eq!(owner, super::super::tests::test_client(42).owner);
                assert_eq!(app, 42);
                count.set(count.get() + 1);
                if late {
                    append(root, "cloud_log.txt", EXIT);
                }
                std::future::ready(late)
            };
            for t in (2..=20).step_by(2) {
                assert!(!game
                    .sample(&mut progress, &[], Duration::from_secs(t), check)
                    .now_or_never()
                    .unwrap());
            }
            assert_eq!(count.get(), 1);
            assert!(!game.completed());
            if late {
                append(root, "cloud_log.txt", UPLOADED);
                for t in [22, 24] {
                    assert_eq!(
                        game
                            .sample(&mut progress, &[], Duration::from_secs(t), check)
                            .now_or_never()
                            .unwrap(),
                        t == 24
                    );
                }
                assert_eq!(count.get(), 1);
                assert!(game.verified(&[]));
            }
        }
    }

    #[test]
    fn refresh_requires_a_new_complete_lifecycle_without_another_boot() {
        let (boot, run) = CONTENT.split_at(CONTENT.find("[t] AppID").unwrap());
        assert!(content_finished(boot, None, true));
        assert!(!content_finished(CONTENT, None, true));
        assert!(!content_finished("", None, true));
        assert!(!content_finished(
            &format!("{boot}[t] AppID 42 update started\n"),
            None,
            true
        ));
        assert!(content_finished(run, Some(42), false));
        for other in [
            boot,
            CONTENT,
            "",
            "[t] AppID 42 state changed : Fully Installed,\n",
        ] {
            assert!(!content_finished(other, Some(42), false));
        }
        assert!(!content_finished(run, Some(43), false));
        assert!(!content_finished(&format!("{run}{run}"), Some(42), false));
    }

    #[test]
    fn only_a_single_complete_game_can_release_a_cold_client() {
        assert!(single_game_finished(CONTENT, 42));
        assert!(!single_game_finished(CONTENT, 43));
        for other in [
            "[t] Client version: 100",
            "[t] AppID 43 state changed : Fully Installed,App Running,",
            "[t] Download started",
            "[t] AppID 42 state changed : Update Required,",
            "broken record",
        ] {
            assert!(!single_game_finished(&format!("{CONTENT}{other}\n"), 42));
            assert!(!single_game_finished(&format!("{other}\n{CONTENT}"), 42));
        }
        assert!(!single_game_finished(
            &CONTENT.replace("App Running,", ""),
            42
        ));
        assert!(!single_game_finished(
            &CONTENT.replace("Client version:", "??"),
            42
        ));
    }

    #[test]
    fn a_long_match_can_renew_and_release_its_update_pause() {
        let running = "[t] AppID 42 state changed : Fully Installed,App Running,";
        let disable =
            "[t] App 42 updates disabled for 300 seconds (until Tue Dec 29 02:33:29 2026)";
        let disabled = format!("{running}Updated Disabled by app,");
        let renew = disable.replace("02:33:29", "02:37:29");
        let enable = "[t] App 42 updates now enabled";
        let pause = format!("{disable}\n{disabled}\n{renew}\n{enable}\n{running}");
        let session = |events: &str| CONTENT.replace(running, &format!("{running}\n{events}"));
        assert!(single_game_finished(&session(&pause), 42));
        assert!(single_game_finished(
            &session(&format!("{disable}\n{disabled}\n{enable}\n{running}")),
            42
        ));
        for ambiguous in [
            running.to_owned(),
            format!("{pause}\n{running}"),
            format!("{pause}\n[t] AppID 42 state changed : Fully Installed,\n{running}"),
            format!("{disable}\n{disabled}"),
            format!("{disable}\n{disabled}\n{enable}"),
            format!("{enable}\n{running}"),
            pause.replace("App 42 updates", "App 43 updates"),
            pause.replace("AppID 42", "AppID 43"),
            pause.replace(&renew, "[t] Download started"),
            pause.replace(&renew, "[t] AppID 42 state changed : Update Required,"),
            pause.replace("02:37:29", "unknown"),
        ] {
            assert!(
                !single_game_finished(&session(&ambiguous), 42),
                "{ambiguous}"
            );
        }
    }

    #[test]
    fn incomplete_cloud_or_another_sync_never_means_idle() {
        let full = format!("{LAUNCH}{EXIT}{UPLOADED}");
        assert!(synced(&full, 42));
        assert!(!synced(&full, 5));
        assert!(!synced(
            &format!("{LAUNCH}{EXIT}[t] [AppID 42] Upload failed\n{UPLOADED}"),
            42
        ));
        assert!(!synced(
            &format!("{LAUNCH}{EXIT}[t] [AppID 42] File conflict\n{UPLOADED}"),
            42
        ));
        for partial in [
            LAUNCH,
            EXIT,
            UPLOADED,
            "",
            &format!("{LAUNCH}{EXIT}"),
            &format!("{LAUNCH}{UPLOADED}{EXIT}"),
            &format!("{full}{LAUNCH}"),
            &format!("{full}[t] [AppID 7] Starting sync (eval,)\n"),
            &format!("{full}[t] [AppID 42] Failed\n"),
        ] {
            assert!(!synced(partial, 42));
        }
    }

    #[test]
    fn a_delayed_scan_cache_write_cannot_complete_a_sync() {
        let late = "[t] [AppID 7] YldWriteCacheDirectoryToFile - empty vector, deleting 'test'\n";
        assert!(synced(&format!("{LAUNCH}{late}{EXIT}{UPLOADED}"), 42));
        assert!(!synced(&format!("{LAUNCH}{late}{EXIT}"), 42));
        assert!(!synced(&format!("{LAUNCH}{EXIT}{late}{UPLOADED}"), 42));
        let other = "[t] [AppID 7] Starting sync (eval,)\n";
        assert!(!synced(
            &format!("{LAUNCH}{other}{late}{EXIT}{UPLOADED}"),
            42
        ));
    }

    #[test]
    fn a_completed_library_scan_before_launch_is_not_a_second_game() {
        let game = format!("{LAUNCH}{EXIT}{UPLOADED}");
        let scan = concat!(
            "[t] [AppID 7] Starting sync (eval,)\n",
            "[t] [AppID 7] File is in sync cfg/game.txt\n",
            "[t] [AppID 7] Eval complete\n",
            "[t] [AppID 8] Starting sync (eval,)\n",
            "[t] [AppID 7] YldWriteCacheDirectoryToFile - saved to 'test'\n",
            "[t] [AppID 8] Eval complete\n",
        );
        for (start, _) in scan.match_indices("[t]") {
            assert!(synced(&format!("{}{game}", &scan[start..]), 42));
        }
        for marker in [
            "[AppID 7] Starting sync (eval,)",
            "[AppID 7] Starting sync (up,AC Exit,)",
            "[AppID 760] Starting sync (Get App Quota Usage,)",
            "[AppID 7] File conflict",
            "[AppID 7] Need to upload file settings.cfg",
            "[AppID 7] File is in sync cfg/game.txt",
        ] {
            assert!(!synced(&format!("{scan}[t] {marker}\n{game}"), 42));
        }
        assert!(!synced(
            &format!("{}{game}", scan.replace("8] Eval", "7] Eval")),
            42
        ));
        assert!(!synced(&format!("{game}{scan}"), 42));
    }

    #[test]
    fn real_upload_requires_the_batch_and_each_file_to_succeed() {
        let changes = [
            "Need to upload file settings.cfg",
            "Need to upload file saves/игра.sav",
            "Upload batch initiated, ID: 11, ChangeNumber: 145, App Build ID: 993",
            "HTTP upload for file 'settings.cfg' beginning . . .",
            "HTTP upload for file 'saves/игра.sav' beginning . . .",
            "HTTP upload for file 'settings.cfg' (offset=0, length=5360) to (server), path /test - success.",
            "Upload OK for file saves/игра.sav",
            "Upload OK for file settings.cfg",
            "Upload complete, result OK",
            "YldWriteCacheDirectoryToFile - saved to 'test'",
        ];
        let mut log = format!("{LAUNCH}{EXIT}");
        for (i, event) in changes.iter().enumerate() {
            log.push_str(&format!("[t] [AppID 42] {event}\r\n"));
            assert_eq!(synced(&log, 42), i >= 8);
        }
        for (from, to) in [
            (
                "Upload OK for file settings.cfg",
                "Upload OK for file other.cfg",
            ),
            (
                "Upload OK for file settings.cfg",
                "Upload OK for file saves/игра.sav",
            ),
            ("[AppID 42] HTTP", "[AppID 5] HTTP"),
            ("success.", "failure."),
            ("result OK", "result Fail"),
            (
                "Upload complete, result OK",
                "Upload complete in build list",
            ),
            ("ID: 11", "ID: error"),
        ] {
            assert!(!synced(&log.replace(from, to), 42));
        }
        assert!(!synced(
            &format!("{LAUNCH}{EXIT}[t] [AppID 42] {}\n", changes[8]),
            42
        ));
    }

    #[test]
    fn direct_entry_requires_its_own_exit_and_completed_transfer() {
        let start = "[t] [AppID 42] Starting sync (up,AC Exit,)\n";
        let scan = "[t] [AppID 42] Running AutoCloud on exit. Looking for new and updated files\n";
        let skip = "[t] [AppID 42]     No launch record found. Skipping looking for files added/removed while the game was running\n";
        let done = "[t] [AppID 42] AutoCloud complete\n";
        let upload = "[t] [AppID 42] Upload complete in build list\n";
        let sample = format!("{start}{scan}{skip}{done}{upload}");
        let config = [
            "[t] [AppID 7] Starting sync (down,)\n",
            "[t] [AppID 7] Currently already synced to global change number '22', should be nothing to download\n",
            "[t] [AppID 7] Download complete in build list\n",
            "[t] [AppID 7] Successfully synced to ChangeNumber 0\n",
            "[t] [Roaming Config] OnRemoteStorageSyncedClient() - result OK\n",
        ];
        for i in 0..config.len() {
            assert!(transfer_finished(
                &format!("{}{sample}", config[i..].concat()),
                42,
                true
            ));
            if i > 0 {
                assert!(!transfer_finished(
                    &format!("{}{sample}", config[..i].concat()),
                    42,
                    true
                ));
            }
        }
        assert!(!transfer_finished(
            &format!("{}{sample}", config.concat().replace("result OK", "failed")),
            42,
            true
        ));
        assert!(transfer_finished(&sample, 42, true));
        assert!(!synced(&sample, 42));
        assert!(!transfer_finished(&sample, 41, true));
        for record in [start, done, upload] {
            assert!(!transfer_finished(&sample.replace(record, ""), 42, true));
        }
        for other in [
            "[t] [AppID 53] Starting sync (up,AC Exit,)\n",
            "[t] [AppID 42] Conflict\n",
            scan,
            skip,
        ] {
            assert!(!transfer_finished(
                &format!("{start}{scan}{skip}{other}{done}{upload}"),
                42,
                true
            ));
        }
    }

    // Only the opt-in desktop diagnostics enumerate windows.
    fn visible_client(pid: u32, root: &Path) -> bool {
        use windows_sys::Win32::{
            Foundation::{HWND, LPARAM},
            UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible},
        };
        struct Context<'a> {
            pid: u32,
            root: &'a Path,
        }
        unsafe extern "system" fn check(window: HWND, data: LPARAM) -> i32 {
            let ctx = unsafe { &*(data as *const Context<'_>) };
            let mut owner = 0;
            if unsafe { IsWindowVisible(window) } != 0
                && unsafe { GetWindowThreadProcessId(window, &mut owner) } != 0
                && (owner == ctx.pid
                    || super::super::process_image_path(owner)
                        .is_some_and(|p| super::super::webhelper_in_root(&p, ctx.root)))
            {
                return 0;
            }
            1
        }
        let ctx = Context { pid, root };
        unsafe { EnumWindows(Some(check), &ctx as *const _ as LPARAM) == 0 }
    }

    #[test]
    #[ignore = "read only a running background client and a foreground game"]
    fn inspect_game_desktops() {
        let logs = std::env::var_os("DASH_TEST_STEAM_LOGS").expect("DASH_TEST_STEAM_LOGS");
        let root = Path::new(&logs).parent().unwrap();
        let pid = super::super::number(super::super::ACTIVE, "pid");
        let game: u32 = std::env::var("DASH_TEST_GAME_PID")
            .unwrap()
            .parse()
            .unwrap();
        assert_ne!(pid, 0);
        assert!(super::super::running(pid, &root.join("steam.exe")));
        assert!(super::super::desktop::on_dash_desktop(pid), "Steam desktop");
        assert!(
            !visible_client(pid, root),
            "Steam UI on interactive desktop"
        );
        assert!(super::super::process_image_path(game).is_some());
        assert!(
            !super::super::desktop::on_dash_desktop(game),
            "game desktop"
        );
        assert_eq!(super::super::number(super::super::ACTIVE, "pid"), pid);
    }

    #[test]
    #[ignore = "read only a currently idle Steam client, without launching or closing anything"]
    fn inspect_idle_registered_client() {
        let logs = std::env::var_os("DASH_TEST_STEAM_LOGS").expect("DASH_TEST_STEAM_LOGS");
        let root = Path::new(&logs).parent().unwrap();
        let pid = super::super::number(super::super::ACTIVE, "pid");
        assert_ne!(pid, 0);
        assert!(super::super::running(pid, &root.join("steam.exe")));
        assert!(Checkpoint::begin(root, "content_log.txt").is_some());
        assert!(Checkpoint::begin(root, "cloud_log.txt").is_some());
        assert_eq!(super::super::other_writer(0, None, pid), Some(false));
        assert!(explicitly_zero(r"Software\Valve\Steam", "RunningAppID"));
        assert!(!visible_client(pid, root));
        if std::env::var_os("DASH_TEST_BACKGROUND").is_some() {
            assert!(super::super::desktop::on_dash_desktop(pid));
        }
    }

    #[test]
    #[ignore = "read only the last launch in local Steam content and Cloud logs"]
    fn inspect_last_local_sync() {
        use std::io::{Read, Seek, SeekFrom};
        let dir = std::env::var_os("DASH_TEST_STEAM_LOGS").expect("DASH_TEST_STEAM_LOGS");
        let id = std::env::var("DASH_TEST_STEAM_APP")
            .unwrap()
            .parse::<u32>()
            .unwrap();
        let tail = |name| {
            let mut file = fs::File::open(Path::new(&dir).join(name)).unwrap();
            let offset = file.metadata().unwrap().len().saturating_sub(256 * 1024);
            file.seek(SeekFrom::Start(offset)).unwrap();
            let mut bytes = zeroize::Zeroizing::new(Vec::new());
            file.take(256 * 1024).read_to_end(&mut bytes).unwrap();
            bytes
        };
        // A bounded tail may begin inside a UTF-8 character in an older line.
        fn lines(raw: &[u8]) -> &str {
            let from = raw.iter().position(|b| *b == b']').unwrap();
            std::str::from_utf8(&raw[from..]).unwrap()
        }
        let raw = tail("cloud_log.txt");
        let start = format!("] [AppID {id}] Starting sync (AC Launch,down,)");
        let cloud = lines(&raw);
        let direct = std::env::var_os("DASH_TEST_BACKGROUND").is_some();
        let marker = if direct {
            format!("] [AppID {id}] Starting sync (up,AC Exit,)")
        } else {
            start
        };
        let last = &cloud[cloud.rfind(&marker).unwrap()..];
        assert!(last.ends_with('\n') && transfer_finished(last, id, direct));
        if std::env::var_os("DASH_TEST_COLD_SCAN").is_some() {
            let boot = &cloud[cloud.rfind("] Client version: ").unwrap()..];
            let from = boot.find("] Starting sync (eval,)").unwrap();
            let first = boot[..from].rfind("] [AppID ").unwrap();
            assert!(transfer_finished(&boot[first..], id, direct));
            if direct {
                let begin = boot.find("] [AppID 7] Starting sync (down,)").unwrap();
                let end = boot.find(&marker).unwrap();
                // Every complete record boundary where the launch checkpoint
                // could fall, including in the middle of the library scan.
                for (line, _) in boot[begin..end].match_indices("] [") {
                    let offset = begin + line;
                    let row = &boot[offset..];
                    if row.starts_with("] [AppID ") || row.starts_with("] [Roaming Config]") {
                        assert!(
                            transfer_finished(row, id, true),
                            "checkpoint at byte {offset}"
                        );
                    }
                }
            }
        }
        let raw = tail("content_log.txt");
        let content = lines(&raw);
        let last = &content[content.rfind("] Client version: ").unwrap()..];
        if std::env::var_os("DASH_TEST_EARLIER_GAME").is_some() {
            assert!(!single_game_finished(last, id));
            if std::env::var_os("DASH_TEST_QUICK_REPLAY").is_some() {
                let running = format!("] AppID {id} state changed : Fully Installed,App Running,");
                let done = format!("] AppID {id} state changed : Fully Installed,");
                let split = last
                    .lines()
                    .find(|line| line.trim_end().ends_with(&done))
                    .unwrap();
                let end = last.find(split).unwrap() + split.len();
                assert!(content_finished(&last[..end], Some(id), true));
                assert!(last[end..].contains(&running));
                assert!(content_finished(&last[end..], Some(id), false));
                let boot = &cloud[cloud.rfind("] Client version: ").unwrap()..];
                let first = boot.find(&marker).unwrap();
                let second = boot.rfind(&marker).unwrap();
                assert!(first < second);
                let boundary = boot[..second].rfind('\n').unwrap() + 1;
                assert!(transfer_finished(&boot[first..boundary], id, direct));
                assert!(transfer_finished(&boot[boundary..], id, direct));
            }
            return;
        }
        assert!(last.ends_with('\n') && single_game_finished(last, id));
    }

    #[test]
    fn ignore_stale_partial_and_rotated_sync_records() {
        let tmp = tempfile::tempdir().unwrap();
        let logs = tmp.path().join("logs");
        fs::create_dir(&logs).unwrap();
        let path = logs.join("cloud_log.txt");
        let body = format!("{LAUNCH}{EXIT}{UPLOADED}");
        fs::write(&path, "unfinished").unwrap();
        assert!(Checkpoint::begin(tmp.path(), "cloud_log.txt").is_none());
        fs::write(&path, &body).unwrap();
        let mark = Checkpoint::begin(tmp.path(), "cloud_log.txt").unwrap();
        assert!(mark.records(tmp.path()).is_none());
        let append = |text: &str| {
            fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap()
        };
        append(body.trim_end());
        assert!(mark.records(tmp.path()).is_none());
        append("\n");
        assert!(synced(&mark.records(tmp.path()).unwrap(), 42));
        fs::rename(&path, logs.join("rotated")).unwrap();
        fs::write(&path, body.repeat(3)).unwrap();
        assert!(mark.records(tmp.path()).is_none());
    }
}
