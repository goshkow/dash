use super::*;
use crate::accounts::epic::GameLicense;
use sha1::{Digest, Sha1};

const NAME: &str = "ns:item:Orbit";
const GUID: &str = "0123456789ABCDEF0123456789ABCDEF";

fn section(out: &mut Vec<u8>, fields: &[u8]) {
    out.extend((fields.len() as u32 + 5).to_le_bytes());
    out.push(0);
    out.extend(fields);
}

fn binary(app: &str, exe: &str) -> Vec<u8> {
    binary_build(app, exe, "v1")
}

fn binary_build(app: &str, exe: &str, version: &str) -> Vec<u8> {
    let mut head = 12u32.to_le_bytes().to_vec();
    head.push(0);
    head.extend(1u32.to_le_bytes());
    for name in [app, version, exe, ""] {
        head.extend((name.len() as i32 + 1).to_le_bytes());
        head.extend(name.as_bytes());
        head.push(0);
    }
    head.extend([0; 16]);
    let mut body = Vec::new();
    section(&mut body, &head);
    for _ in 0..3 {
        section(&mut body, &[0; 4]);
    }
    let mut data = Vec::new();
    for x in [0x44be_c00cu32, 41, body.len() as u32, body.len() as u32] {
        data.extend(x.to_le_bytes());
    }
    data.extend(Sha1::digest(&body));
    data.push(0);
    data.extend(12u32.to_le_bytes());
    data.extend(body);
    data
}
fn install(dir: &Path) {
    let meta = dir.join(".egstore");
    fs::create_dir_all(&meta).unwrap();
    fs::write(dir.join("Orbit.exe"), b"dummy fixture").unwrap();
    fs::write(
        meta.join(format!("{GUID}.manifest")),
        binary("Orbit", "Orbit.exe"),
    )
    .unwrap();
    fs::write(
        meta.join(format!("{GUID}.mancpn")),
        r#"{"FormatVersion":0,"CatalogNamespace":"ns","CatalogItemId":"item","AppName":"Orbit"}"#,
    )
    .unwrap();
}
fn scan(root: &Path, license: &str, disabled: bool) -> PathBuf {
    let paths = Sources {
        roots: vec![root.join("Games")],
        epic: root.into(),
        classic: root.join("Classic"),
        steam: root.join("Steam"),
        steam_history: None,
        active: 0,
    };
    let mut r = Report::default();
    let lib = Library {
        games: vec![GameLicense {
            title: "Licensed".into(),
            app: license.into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    from_account(&mut r, &lib);
    r.prefs.disable_discovery = disabled;
    recover(&mut r, Some(&lib), &paths, &mut discovery::SizeBudget::new());
    assert_eq!(r.games.len(), 1);
    assert_eq!(r.games[0].sources.len(), 1);
    assert_eq!(r.games[0].sources[0].target, Target::Epic(license.into()));
    r.games[0].sources[0].dir.clone()
}

#[test]
fn fallback_binds_exact_catalog_and_rechecks_executable_on_hits() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("Games/Unrelated name");
    install(&dir);
    assert!(scan(temp.path(), NAME, true).as_os_str().is_empty());
    assert!(scan(temp.path(), "other:item:Orbit", false)
        .as_os_str()
        .is_empty());
    assert_eq!(scan(temp.path(), NAME, false), dir);
    fs::remove_file(dir.join("Orbit.exe")).unwrap();
    assert!(scan(temp.path(), NAME, false).as_os_str().is_empty());
}

#[test]
fn import_and_update_probe_reject_stale_or_unqualified_builds() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let dir = root.join("Games/Orbit");
    install(&dir);
    let probe = |app: &str| {
        client_installation_at(app, &dir, root, root)
            .ok()?
            .entry(app, &dir, None)
    };
    let ready = || assert_eq!(probe(NAME), Some(("Orbit.exe".into(), "v1".into())));
    ready();
    assert_eq!(probe("other:item:Orbit"), None);
    let pending = dir.join(".egstore/bps");
    fs::create_dir(&pending).unwrap();
    assert_eq!(probe(NAME), None);
    fs::remove_dir(&pending).unwrap();
    fs::remove_file(dir.join(format!(".egstore/{GUID}.mancpn"))).unwrap();
    assert_eq!(probe(NAME), None);

    let launcher = root.join("UnrealEngineLauncher");
    fs::create_dir(&launcher).unwrap();
    let dat = launcher.join("LauncherInstalled.dat");
    let mut game = serde_json::json!({"AppName":"Orbit", "InstallLocation":dir, "AppVersion":"v1"});
    let write = |row: &Value| {
        fs::write(
            &dat,
            serde_json::json!({"InstallationList":[row]}).to_string(),
        )
        .unwrap()
    };
    write(&game);
    assert_eq!(probe(NAME), None);
    game["NamespaceId"] = "ns".into();
    game["ItemId"] = "item".into();
    write(&game);
    ready();
    game["AppVersion"] = "older".into();
    write(&game);
    assert_eq!(probe(NAME), None);
    game["AppVersion"] = "v1".into();
    write(&game);
    let log = root.join("installations.jsonl");
    let row = serde_json::json!({"namespace":"ns","itemId":"item","artifactId":"Orbit",
        "complete":false,"platform":"Windows"});
    fs::write(log, row.to_string()).unwrap();
    assert_eq!(probe(NAME), None);
}

#[test]
fn missing_ambiguous_moving_or_deleted_sidecars_do_not_create_games() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("Games/Orbit");
    let store = dir.join(".egstore");
    install(&dir);
    let absent = || assert!(scan(temp.path(), NAME, false).as_os_str().is_empty());
    fs::create_dir(store.join("bps")).unwrap();
    absent();
    fs::remove_dir(store.join("bps")).unwrap();
    let log = temp.path().join("installations.jsonl");
    fs::write(
        &log,
        r#"{"artifactId":"Orbit","namespace":"ns","itemId":"item","complete":false}"#,
    )
    .unwrap();
    absent();
    fs::remove_file(&log).unwrap();
    let file = store.join(format!("{GUID}.manifest"));
    fs::write(&file, binary("Other", "Orbit.exe")).unwrap();
    absent();
    fs::write(&file, binary("Orbit", "..\\outside.exe")).unwrap();
    fs::write(temp.path().join("Games/outside.exe"), b"x").unwrap();
    absent();
    let mut broken = binary("Orbit", "Orbit.exe");
    broken[16] ^= 123;
    fs::write(&file, broken).unwrap();
    absent();
    fs::remove_file(&file).unwrap();
    absent();
    install(&dir);
    install(&temp.path().join("Games/Orbit duplicate"));
    absent();
}

#[test]
fn merged_artifacts_keep_both_verified_paths_and_sizes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let paths = Sources {
        roots: vec![root.join("Games")],
        epic: root.into(),
        classic: root.join("Classic"),
        steam: root.join("Steam"),
        steam_history: None,
        active: 0,
    };
    let a = root.join("Games/One");
    let b = root.join("Games/Two");
    install(&a);
    install(&b);
    fs::write(
        b.join(format!(".egstore/{GUID}.manifest")),
        binary("Beta", "Orbit.exe"),
    )
    .unwrap();
    fs::write(
        b.join(format!(".egstore/{GUID}.mancpn")),
        r#"{"FormatVersion":0,"CatalogNamespace":"ns","CatalogItemId":"item","AppName":"Beta"}"#,
    )
    .unwrap();
    let lib = Library {
        games: [NAME, "ns:item:Beta"]
            .map(|app| GameLicense {
                title: "Licensed".into(),
                app: app.into(),
                ..Default::default()
            })
            .into_iter()
            .collect(),
        ..Default::default()
    };
    let mut r = Report::default();
    let g = add(&mut r, "Licensed", NAME, Default::default(), 0, 0).unwrap();
    attach(
        &mut r.games[g],
        Launch {
            target: Target::Epic("ns:item:Beta".into()),
            dir: Default::default(),
            bytes: 0,
        },
    );
    recover(&mut r, Some(&lib), &paths, &mut discovery::SizeBudget::new());
    let sources = &r.games[g].sources;
    assert_eq!(sources[0].dir, a);
    assert_eq!(sources[1].dir, b);
    assert!(sources.iter().all(|s| s.bytes > 0));
}

fn round_trip(dir: &Path, app: &str, version: &str, real: bool) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let paths = Sources {
        roots: vec![root.join("Games")],
        epic: root.into(),
        classic: root.join("Classic"),
        steam: root.join("Steam"),
        steam_history: None,
        active: 0,
    };
    let lib = Library {
        games: vec![GameLicense {
            title: "Licensed".into(),
            app: app.into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let index = root.join("DASH/index.json");
    let imported = || {
        client_installation_at(app, dir, &paths.epic, &paths.classic)
            .ok()?
            .entry(app, dir, Some(&index))
    };
    let probe = || {
        let mut r = Report::default();
        from_account(&mut r, &lib);
        recover_at(
            &mut r,
            &lib,
            &paths,
            Some(&index),
            &mut discovery::SizeBudget::new(),
        );
        r.games[0].sources[0].dir.clone()
    };
    let ids: Vec<_> = app.split(':').collect();
    let mut row = serde_json::json!({"namespace":ids[0],"itemId":ids[1],"artifactId":ids[2],
        "platform":"Windows","complete":true,"dir":dir,"version":version,"launchCommand":"MUST_NOT_BE_RECORDED"});
    if real {
        let log = std::env::var_os("LOCALAPPDATA").unwrap();
        let data =
            fs::read_to_string(PathBuf::from(log).join("com.epicgames.eglv2/installations.jsonl"))
                .unwrap();
        let (_, recorded) = installation_rows(&data)
            .rev()
            .flatten()
            .find(|(k, _)| k == app)
            .unwrap();
        assert_eq!(recorded["complete"], true);
        assert!(same_installation_dir(
            Path::new(text(&recorded["dir"])),
            dir
        ));
        assert_eq!(text(&recorded["version"]), version);
        row["launchExecutable"] = recorded["launchExecutable"].clone();
    } else {
        row["launchExecutable"] = "Orbit.exe".into();
    }
    let file = root.join("installations.jsonl");
    let alias = !real && {
        let (_, path) = sidecar(dir).unwrap();
        let mut budget = MAX_INPUT;
        inspect(&path, &mut budget).unwrap().artifact != ids[2]
    };
    if alias {
        for (exe, build) in [
            ("Different.exe", version),
            ("Orbit.exe", "wrong"),
            ("../Orbit.exe", version),
        ] {
            let mut other = row.clone();
            other["launchExecutable"] = exe.into();
            other["version"] = build.into();
            fs::write(&file, other.to_string()).unwrap();
            assert!(probe().as_os_str().is_empty());
            assert!(!index.exists());
        }
    }
    fs::write(&file, row.to_string()).unwrap();
    assert!(probe().as_os_str().is_empty()); // EGL log takes precedence.
    assert!(!fs::read_to_string(&index)
        .unwrap()
        .contains("MUST_NOT_BE_RECORDED"));
    if !real {
        let mut existing = Report::default();
        from_account(&mut existing, &lib);
        existing.games[0].sources[0].dir = dir.into();
        existing.games[0].sources[0].bytes = 45678;
        recover_at(
            &mut existing,
            &lib,
            &paths,
            Some(&index),
            &mut discovery::SizeBudget::new(),
        );
        let pending = dir.join(".egstore/bps");
        fs::create_dir(&pending).unwrap();
        assert!(probe().as_os_str().is_empty());
        fs::remove_dir(&pending).unwrap();
    }
    fs::remove_file(&file).unwrap();
    assert_eq!(probe(), dir);
    assert_eq!(probe(), dir);
    if !real {
        assert_eq!(imported(), Some(("Orbit.exe".into(), version.into())));
    }
    if alias {
        let (_, manifest) = sidecar(dir).unwrap();
        let original = fs::read(&manifest).unwrap();
        fs::write(&manifest, binary("OtherBuild", "Orbit.exe")).unwrap();
        assert!(probe().as_os_str().is_empty());
        assert_eq!(imported(), None);
        fs::write(&manifest, original).unwrap();
        assert_eq!(probe(), dir);
    }
    if !real {
        let mut restored = Report::default();
        from_account(&mut restored, &lib);
        recover_at(
            &mut restored,
            &lib,
            &paths,
            Some(&index),
            &mut discovery::SizeBudget::new(),
        );
        assert_eq!(restored.games[0].sources[0].bytes, 45678);
        let old = fs::read_to_string(&index).unwrap();
        let mut data: Value = serde_json::from_str(&old).unwrap();
        data[app]["id"][1] = 0.into();
        fs::write(&index, data.to_string()).unwrap();
        assert!(probe().as_os_str().is_empty());
        assert_eq!(imported(), None);
        fs::write(&index, old).unwrap();
    }
    row["complete"] = false.into();
    fs::write(&file, row.to_string()).unwrap();
    assert!(probe().as_os_str().is_empty());
    fs::remove_file(&file).unwrap();
    assert!(probe().as_os_str().is_empty());
}

#[test]
fn bounded_manifest_inspection_is_cached_and_rechecks_build() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Game");
    install(&root);
    let (_, path) = sidecar(&root).unwrap();
    let mut budget = path.metadata().unwrap().len();
    assert!(inspect(&path, &mut budget).is_none());
    let mut budget = MAX_INPUT;
    let hint = inspect(&path, &mut budget).unwrap();
    assert_eq!(hint.artifact, "Orbit");
    assert!(hint.present(&root, Some("v1")));
    let balance = budget;
    assert!(!inspect(&path, &mut budget)
        .unwrap()
        .present(&root, Some("other")));
    assert_eq!(budget, balance);
}

#[test]
fn internal_name_requires_matching_v2_entry_and_pinned_build() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("Custom location");
    install(&dir);
    let meta = dir.join(".egstore");
    let file = meta.join(format!("{GUID}.manifest"));
    fs::write(&file, binary("OrbitReleaseBuilds", "Orbit.exe")).unwrap();
    fs::remove_file(meta.join(format!("{GUID}.mancpn"))).unwrap();
    round_trip(&dir, NAME, "v1", false);
}

#[test]
fn v2_game_survives_drive_change_without_client_but_a_copy_cannot_replace_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let old = root.join("Моя коллекция/Orbit");
    // Simulate reassignment by preserving the path below the drive prefix.
    let disk = root.join("new-drive");
    let moved = disk.join(old.strip_prefix(old.ancestors().last().unwrap()).unwrap());
    let paths = Sources {
        roots: vec![disk.join("Games")],
        epic: root.into(),
        classic: root.join("Classic"),
        steam: root.join("Steam"),
        steam_history: None,
        active: 0,
    };
    let lib = Library {
        games: vec![GameLicense {
            title: "Orbit".into(),
            app: NAME.into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let index = root.join("DASH/index.json");
    let scan = || {
        let mut r = Report::default();
        from_account(&mut r, &lib);
        recover_at(
            &mut r,
            &lib,
            &paths,
            Some(&index),
            &mut discovery::SizeBudget::new(),
        );
        r.games[0].sources[0].dir.clone()
    };
    let imported = |dir: &Path| {
        client_installation_at(NAME, dir, &paths.epic, &paths.classic)
            .unwrap()
            .entry(NAME, dir, Some(&index))
    };
    let install_v2 = |dir: &Path| {
        install(dir);
        fs::remove_file(dir.join(format!(".egstore/{GUID}.mancpn"))).unwrap();
        fs::write(
            dir.join(format!(".egstore/{GUID}.manifest")),
            binary("OrbitReleaseBuilds", "Orbit.exe"),
        )
        .unwrap();
    };
    install_v2(&old);
    let log = root.join("installations.jsonl");
    let row = serde_json::json!({"namespace":"ns","itemId":"item","artifactId":"Orbit",
        "complete":true,"platform":"Windows","dir":old,"version":"v1","launchExecutable":"Orbit.exe"});
    fs::write(&log, row.to_string()).unwrap();
    scan();
    assert!(index.is_file());
    fs::remove_file(&log).unwrap();
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(&old, &moved).unwrap();
    install_v2(&old);
    assert_eq!(scan(), moved);
    assert_eq!(imported(&old), None);
    assert_eq!(imported(&moved), Some(("Orbit.exe".into(), "v1".into())));
    fs::rename(&moved, root.join("offline")).unwrap();
    install_v2(&moved);
    assert!(scan().as_os_str().is_empty());
    assert_eq!(imported(&moved), None);
}

#[test]
fn recover_v2_without_companion_only_after_exact_verified_history() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("Custom location");
    install(&dir);
    fs::remove_file(dir.join(format!(".egstore/{GUID}.mancpn"))).unwrap();
    round_trip(&dir, NAME, "v1", false);
}

#[test]
#[ignore = "Read-only check of installed Epic BuildPatch header against an isolated copy of the DASH index"]
fn local_epic_buildpatch_manifest_recovery() {
    let app = std::env::var("DASH_EPIC_APP").unwrap();
    let dir = PathBuf::from(std::env::var_os("DASH_EPIC_DIR").unwrap());
    let version = std::env::var("DASH_EPIC_BUILD_VERSION").unwrap();
    round_trip(&dir, &app, &version, true);
}

fn bare(dir: &Path, app: &str, exe: &str) {
    bare_build(dir, app, exe, "v1");
}

fn bare_build(dir: &Path, app: &str, exe: &str, version: &str) {
    let meta = dir.join(".egstore");
    fs::create_dir_all(&meta).unwrap();
    fs::write(dir.join(exe), b"dummy fixture").unwrap();
    fs::write(
        meta.join(format!("{GUID}.manifest")),
        binary_build(app, exe, version),
    )
    .unwrap();
}

fn disk_scan(root: &Path, lib: Option<&Library>, r: &mut Report) {
    let paths = Sources {
        roots: vec![root.join("Games")],
        epic: root.join("client"),
        classic: root.join("classic"),
        steam: root.join("Steam"),
        steam_history: None,
        active: 0,
    };
    if let Some(lib) = lib {
        from_account(r, lib);
    }
    recover(r, lib, &paths, &mut discovery::SizeBudget::new());
}

fn assert_unlicensed(report: &Report, dir: &Path, title: &str, app: &str) {
    assert!(report.epic_probes.is_empty());
    let mut games = report.games.iter().filter(|g| g.owned);
    let g = games.next().expect("expected an installed Epic tile");
    assert!(games.next().is_none());
    assert_eq!(g.title, title);
    assert!(g.installed() && g.available(Some(Store::Epic), true));
    assert_eq!(g.sources.len(), 1);
    assert_eq!(g.sources[0].target, Target::Epic(app.into()));
    assert_eq!(g.sources[0].dir, dir);
    assert!(g.epic_licenses().next().is_none());
}

#[test]
fn bare_epic_copy_shows_catalog_name_without_fabricating_a_license() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Games/AlanWake2");
    bare(&dir, GUID, "AlanWake2.exe");
    let empty = Library::default();
    for lib in [None, Some(&empty)] {
        let mut r = Report {
            games: catalog(),
            ..Default::default()
        };
        disk_scan(tmp.path(), lib, &mut r);
        assert_unlicensed(&r, &dir, "Alan Wake 2", GUID);
        assert!(entry(&format!("ns:item:{GUID}"), &dir, None, None).is_none());
    }
}

#[test]
fn bare_epic_copy_only_fills_a_unique_matching_licensed_build() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Games/Orbit");
    bare(&dir, "Orbit", "Orbit.exe");
    let item = |app: &str, title: &str, version: &str| GameLicense {
        app: app.into(),
        title: title.into(),
        version: version.into(),
        ..Default::default()
    };
    let exact = item(NAME, "Orbit", "v1");
    let scan = |games| {
        let lib = Library { games, ..Default::default() };
        let mut r = Report::default();
        disk_scan(tmp.path(), Some(&lib), &mut r);
        r
    };
    let r = scan(vec![exact.clone()]);
    assert_eq!(r.games.len(), 1);
    assert_eq!(r.games[0].sources.len(), 1);
    assert_eq!(r.games[0].sources[0].dir, dir);
    assert_eq!(r.games[0].sources[0].target, Target::Epic(NAME.into()));
    assert!(entry(NAME, &dir, None, None).is_none());
    for conflicting in [
        vec![item(NAME, "Orbit", "v2")],
        vec![item(NAME, "Orbit", "")],
        vec![item(NAME, "Other", "v1")],
        vec![item("ns:item:Other", "Orbit", "v1")],
        vec![exact.clone(), item("other:item:Orbit", "Orbit", "v1")],
    ] {
        assert!(scan(conflicting).games.iter().all(|g| !g.installed()));
    }
    assert_unlicensed(&scan(Vec::new()), &dir, "Orbit", "Orbit");
    bare(&tmp.path().join("Games/duplicate"), "Orbit", "Orbit.exe");
    assert!(!scan(vec![exact]).games[0].installed());
}

#[test]
fn bare_epic_copy_respects_uninstall_ignore_and_client_precedence() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("Games/Orbit");
    bare(&dir, "Orbit", "Orbit.exe");
    let absent = |mut r: Report| {
        disk_scan(root, None, &mut r);
        assert!(r.games.is_empty());
    };
    let mut r = Report::default();
    r.removed_epic.insert(dir.clone());
    absent(r);
    let mut r = Report::default();
    r.prefs.disable_discovery = true;
    absent(r);
    for target in [
        Target::Epic(NAME.into()),
        Target::Epic("orbit".into()),
        Target::File(dir.join("Orbit.exe")),
    ] {
        let mut r = Report::default();
        r.prefs.ignored_installs.push(target);
        absent(r);
    }
    let mut r = Report::default();
    r.removed_epic.insert(root.join("old/Orbit"));
    disk_scan(root, None, &mut r);
    assert_unlicensed(&r, &dir, "Orbit", "Orbit");
    for (file, data) in [
        ("client/installations.jsonl",
            r#"{"namespace":"ns","itemId":"item","artifactId":"Orbit","complete":false}"#),
        ("classic/EpicGamesLauncher/Data/Manifests/a.item",
            r#"{"AppName":"Orbit","bIsIncompleteInstall":true}"#),
        ("classic/UnrealEngineLauncher/LauncherInstalled.dat",
            r#"{"InstallationList":[{"AppName":"Orbit","InstallLocation":"D:/other"}]}"#),
        ("Games/Orbit/.egstore/pending/install", "partial"),
        ("Games/Orbit/.egstore/bps/install", "partial"),
    ] {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        absent(Report::default());
        fs::remove_file(path).unwrap();
    }
    fs::remove_dir(dir.join(".egstore/bps")).unwrap();
    fs::remove_file(dir.join("Orbit.exe")).unwrap();
    absent(Report::default());
}

fn probe_license(app: &str, title: &str, version: &str) -> GameLicense {
    GameLicense {
        app: app.into(),
        title: title.into(),
        version: version.into(),
        ..Default::default()
    }
}

#[test]
fn bare_epic_probe_keeps_the_licensed_tile_uninstalled_until_verification() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Games/AlanWake2");
    bare_build(&dir, GUID, "AlanWake2.exe", "1.2.11");
    let lib = Library {
        games: vec![probe_license(NAME, "Alan Wake 2", "1.2.11")],
        ..Default::default()
    };
    let mut r = Report {
        games: catalog(),
        ..Default::default()
    };
    disk_scan(tmp.path(), Some(&lib), &mut r);
    assert_eq!(r.games.iter().filter(|g| g.owned).count(), 1);
    let g = r.games.iter().find(|g| g.owned).unwrap();
    assert_eq!(g.sources.len(), 1);
    assert_eq!(g.sources[0].target, Target::Epic(NAME.into()));
    assert!(g.sources[0].dir.as_os_str().is_empty() && !g.installed());
    assert_eq!(r.epic_probes.len(), 1);
    let probe = &r.epic_probes[0];
    assert_eq!(probe.app, NAME);
    assert_eq!(probe.version, "1.2.11");
    assert_eq!(probe.uid, g.uid);
    assert_eq!(probe.dir, dir);
    assert_eq!(probe.manifest, dir.join(format!(".egstore/{GUID}.manifest")));
    let expected = binary_build(GUID, "AlanWake2.exe", "1.2.11");
    assert_eq!(probe.digest, InstallHint::read(&expected).unwrap().digest);
    assert!(entry(NAME, &dir, None, None).is_none());
}

#[test]
fn bare_epic_probe_rejects_mismatches_ambiguous_builds_and_duplicate_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Games/Orbit");
    bare(&dir, GUID, "Orbit.exe");
    let scan = |games| {
        let mut r = Report::default();
        let lib = Library { games, ..Default::default() };
        disk_scan(tmp.path(), Some(&lib), &mut r);
        r
    };
    let exact = probe_license(NAME, "Orbit", "v1");
    assert_eq!(scan(vec![exact.clone()]).epic_probes.len(), 1);
    for games in [
        vec![probe_license(NAME, "Orbit", "")],
        vec![probe_license(NAME, "Orbit", "v2")],
        vec![probe_license(NAME, "Other", "v1")],
        vec![exact.clone(), probe_license("ns:alt:Second", "Other", "v1")],
        vec![exact.clone(), probe_license("ns:alt:Orbit", "Orbit", "v1")],
    ] {
        assert!(scan(games).epic_probes.is_empty());
    }
    bare(&tmp.path().join("Games/Another"), "OtherAlias", "Orbit.exe");
    let r = scan(vec![exact]);
    assert!(r.epic_probes.is_empty());
    assert_eq!(r.games.len(), 1);
    assert!(!r.games[0].installed());
}

#[test]
fn bare_epic_probe_respects_both_identifiers_and_registered_installations() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("Games/Orbit");
    bare(&dir, GUID, "Orbit.exe");
    let lib = Library {
        games: vec![probe_license(NAME, "Orbit", "v1")],
        ..Default::default()
    };
    let absent = |mut r: Report| {
        disk_scan(root, Some(&lib), &mut r);
        assert!(r.epic_probes.is_empty());
    };
    for target in [
        Target::Epic(NAME.into()),
        Target::Epic(GUID.into()),
        Target::File(dir.join("Orbit.exe")),
    ] {
        let mut r = Report::default();
        r.prefs.ignored_installs.push(target);
        absent(r);
    }
    let mut r = Report::default();
    r.removed_epic.insert(dir.clone());
    absent(r);
    let mut r = Report::default();
    add(&mut r, "Orbit", NAME, root.join("active"), 1, 0).unwrap();
    absent(r);
    fs::create_dir(root.join("client")).unwrap();
    let log = root.join("client/installations.jsonl");
    fs::write(
        &log,
        r#"{"namespace":"ns","itemId":"item","artifactId":"Orbit","complete":false}"#,
    )
    .unwrap();
    absent(Report::default());
    fs::remove_file(log).unwrap();
    let real = root.join("Games/Direct");
    bare(&real, "Orbit", "Orbit.exe");
    let mut r = Report::default();
    disk_scan(root, Some(&lib), &mut r);
    assert!(r.epic_probes.is_empty());
    assert_eq!(r.games[0].sources[0].dir, real);
}

#[test]
fn bare_epic_probe_caps_the_report_without_adding_unlicensed_duplicates() {
    let tmp = tempfile::tempdir().unwrap();
    let mut lib = Library::default();
    for n in 0..8 {
        let title = format!("Orbit {n}");
        let dir = tmp.path().join("Games").join(&title);
        let version = format!("v{n}");
        bare_build(&dir, &format!("Alias{n}"), &format!("Orbit{n}.exe"), &version);
        lib.games.push(probe_license(&format!("ns:item{n}:SKU{n}"), &title, &version));
    }
    let mut r = Report::default();
    disk_scan(tmp.path(), Some(&lib), &mut r);
    assert_eq!(r.games.len(), 8);
    assert_eq!(r.epic_probes.len(), 6);
    assert!(r.games.iter().all(|g| !g.installed()));
}

#[test]
#[ignore = "Read only the specified Epic game directory, without a profile or launcher"]
fn local_unregistered_epic_manifest_card() {
    let dir = PathBuf::from(std::env::var_os("DASH_EPIC_DIR").unwrap());
    let title = std::env::var("DASH_EPIC_TITLE").unwrap();
    let version = std::env::var("DASH_EPIC_BUILD_VERSION").unwrap();
    let app = std::env::var("DASH_EPIC_ARTIFACT").unwrap();
    let (key, file) = sidecar(&dir).expect("one complete BuildPatch manifest");
    assert!(key.is_none());
    let mut budget = MAX_INPUT;
    let hint = inspect(&file, &mut budget).unwrap();
    assert!(hint.present(&dir, Some(&version)));
    let mut copies = orphan::Candidates::default();
    copies.push(dir.clone(), file.clone());
    let mut r = Report {
        games: catalog(),
        ..Default::default()
    };
    copies.apply(
        &mut r,
        &Library::default(),
        &mut BTreeSet::new(),
        &mut budget,
        &mut discovery::SizeBudget::new(),
    );
    assert_unlicensed(&r, &dir, &title, &app);

    // Synthetic identity exercises proposal only. No account or API is used.
    let lib = Library {
        games: vec![probe_license("fixture:item:UnrelatedId", &title, &version)],
        ..Default::default()
    };
    let mut r = Report {
        games: catalog(),
        ..Default::default()
    };
    from_account(&mut r, &lib);
    let mut copies = orphan::Candidates::default();
    copies.push(dir.clone(), file);
    copies.apply(
        &mut r,
        &lib,
        &mut BTreeSet::new(),
        &mut budget,
        &mut discovery::SizeBudget::new(),
    );
    assert_eq!(r.epic_probes.len(), 1);
    assert_eq!(r.epic_probes[0].dir, dir);
    assert_eq!(r.epic_probes[0].digest, hint.digest);
    assert!(r.games.iter().all(|g| !g.installed()));
}
