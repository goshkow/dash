use super::*;

#[test]
fn estimates_exclude_unselected_unknown_and_partially_staged_packs() {
    let mut c = Components::preview_installed(APP, Path::new("tmp"));
    c.network = Some([(HIGH | STREAMED, Some(987)), (EPIC, None)].into());
    assert_eq!(c.download_bytes(), Some(0));
    c.toggle(0);
    assert_eq!(c.download_bytes(), Some(987));
    c.toggle(2);
    assert_eq!(c.download_bytes(), Some(987));
    c.toggle(1);
    assert_eq!(c.download_bytes(), None);
    c.toggle(1);
    c.staged.insert(STREAMED, 1);
    assert_eq!(c.download_bytes(), None);
    c.toggle(2);
    assert_eq!(c.download_bytes(), Some(987));
}

const APP: &str = "ns:item:Fortnite";

fn record(dir: &Path) -> Record {
    Record {
        target: Target::Epic(APP.into()),
        title: "Game".into(),
        directory: dir.into(),
        entry: Entry {
            exe: "Game.exe".into(),
            ..Default::default()
        },
        version: "1".into(),
        bytes: 42,
        index: "a".repeat(64),
        public_steam_dlc: vec![],
        epic_packages: Packages {
            excluded: Some(HIGH | EPIC | STREAMED),
            ..Default::default()
        },
        removed: false,
        retained_exe: None,
        transaction: "f-12".into(),
    }
}

impl Snapshot {
    pub(in crate::install::epic) fn fixture(
        dir: &Path,
        packages: Packages,
        old: &DownloadManifest,
    ) -> Self {
        let mut r = record(dir);
        r.epic_packages = packages;
        r.version.clone_from(&old.build_version_string);
        r.bytes = old.file_manifest_list.iter().map(|f| f.size() as u64).sum();
        let inventory = old
            .file_manifest_list
            .iter()
            .map(|f| {
                (
                    relative(&f.filename).unwrap(),
                    (f.size() as u64, f.file_hash.clone()),
                )
            })
            .collect();
        let mut before = Baseline::from_record(APP, dir, Some(&r), false).unwrap();
        before.external.clone_from(&r.epic_packages.external);
        let mut snapshot = Self::inspect(dir, before, inventory).unwrap();
        snapshot.packages = r.epic_packages;
        snapshot
    }
}

#[test]
fn only_the_current_managed_copy_can_change_components() {
    let dir = Path::new("Game");
    let mut r = record(dir);
    let read = |r: &Record| Baseline::from_record(APP, dir, Some(r), false);
    let original = read(&r).unwrap();
    assert_eq!(Baseline::from_record(APP, dir, None, false), Err(VERIFY));
    assert_eq!(
        Baseline::from_record(APP, dir, Some(&r), true),
        Err(EXTERNAL)
    );
    assert_eq!(
        Baseline::from_record(APP, Path::new("Other"), Some(&r), false),
        Err(VERIFY)
    );
    assert_eq!(
        Baseline::from_record("other:game:Fortnite", dir, Some(&r), false),
        Err(VERIFY)
    );
    r.epic_packages.requested.insert("FortniteBR".into());
    assert_eq!(read(&r), Err(CHANGED)); // Legacy tags and a DASH mask cannot coexist.
    r.epic_packages = Packages::default();
    assert_ne!(original, read(&r).unwrap());
    r = record(dir);
    r.transaction = "f-13".into();
    assert_ne!(original, read(&r).unwrap());
    r = record(dir);
    r.index = "b".repeat(64);
    assert_ne!(original, read(&r).unwrap());
    r.index.clear();
    assert_eq!(read(&r), Err(VERIFY));
    r = record(dir);
    r.removed = true;
    assert_eq!(read(&r), Err(VERIFY));
}

#[test]
fn legacy_selection_binds_build_and_tag_set_until_the_change_commits() {
    let dir = Path::new("Game");
    let mut r = record(dir);
    r.epic_packages = Packages {
        requested: ["FortniteBR".into()].into(),
        confirmed: ["FortniteBR".into()].into(),
        ..Default::default()
    };
    let read = |r: &Record| Baseline::from_record(APP, dir, Some(r), false).unwrap();
    let first = read(&r);
    assert!(first.imported.is_some());
    assert_eq!(first.initial(HIGH | STREAMED), HIGH | STREAMED);
    assert_eq!(
        Baseline::from_record(APP, dir, Some(&r), true),
        Err(EXTERNAL)
    );
    r.epic_packages.requested.insert("unmatched".into());
    assert_ne!(first, read(&r));
    r.epic_packages.requested.remove("unmatched");
    r.version.push('2');
    assert_ne!(first, read(&r));
}

#[test]
fn change_receipt_binds_the_original_install_and_estimate() {
    let dir = Path::new("Game");
    let mut c = Components::preview_installed(APP, dir);
    assert!(!c.changed() && !c.valid() && c.choice().is_err());
    assert_eq!(c.required(), 0);
    assert!(c.toggle(0));
    assert!(c.changed() && c.valid());
    assert_eq!(c.required(), 7_315_781_008);
    assert_eq!(c.bytes(), c.required() + c.installed_bytes().unwrap());
    let json = serde_json::to_vec(&c.choice().unwrap()).unwrap();
    let mut choice: Choice = serde_json::from_slice(&json).unwrap();
    assert!(choice.suitable(APP, dir) && choice.matches_before("f-12"));
    assert!(!choice.suitable(APP, Path::new("Other")) && !choice.matches_before("f-13"));
    choice.required = Some(0);
    assert!(!choice.suitable(APP, dir));
    let fresh = serde_json::to_value(Components::preview(APP, dir).choice().unwrap()).unwrap();
    assert!(fresh.get("before").is_none() && fresh.get("required").is_none());
    let fresh: Choice = serde_json::from_value(fresh).unwrap();
    assert!(!fresh.is_change() && fresh.suitable(APP, dir));
    assert_eq!(fresh.required(), fresh.bytes());
}

#[test]
fn inventory_rejects_bad_totals_and_does_not_credit_missing_or_short_files() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let r = record(dir);
    let mut before = Baseline::from_record(APP, dir, Some(&r), false).unwrap();
    fs::write(dir.join("Game.exe"), b"Game").unwrap();
    fs::write(dir.join("Short"), b"short").unwrap();
    let inventory = storage::Inventory::from([
        ("Game.exe".into(), (4, "a".repeat(40))),
        ("Short".into(), (8, "b".repeat(40))),
        ("Missing".into(), (30, "c".repeat(40))),
    ]);
    let snapshot = Snapshot::inspect(dir, before.clone(), inventory.clone()).unwrap();
    assert_eq!(snapshot.indexed.values().flatten().count(), 1);
    assert!(snapshot.indexed["game.exe"].is_some());
    before.bytes += 1;
    assert!(Snapshot::inspect(dir, before.clone(), inventory.clone()).is_err());
    let mut duplicates = inventory;
    duplicates.insert("GAME.EXE".into(), (1, "b".repeat(40)));
    assert!(Snapshot::inspect(dir, before, duplicates).is_err());
}

fn client(build: &str, tags: &[&str]) -> library::EpicInstall {
    library::EpicInstall::Current {
        tags: Some(tags.iter().map(|s| s.to_string()).collect()),
        exe: "Game.exe".into(),
        version: build.to_owned(),
    }
}

#[test]
fn epic_existing_record_binds_the_picker_without_reapplying_egls_tag_list() {
    use library::EpicInstall;
    let dir = Path::new("Game");
    let mut r = record(dir);
    let read = |r: &Record, found: &EpicInstall| Baseline::with_source(APP, dir, Some(r), found);
    let stale = || client("1", &[]);
    assert_eq!(read(&r, &stale()), Err(VERIFY));
    let excluded = r.epic_packages.excluded;
    let checked = Packages::from_installation(APP, dir, Some(&r), stale()).unwrap();
    assert_eq!(checked.excluded, excluded);
    r.epic_packages = serde_json::from_slice(&serde_json::to_vec(&checked).unwrap()).unwrap();
    let before = read(&r, &stale()).unwrap();
    assert!(before.external.is_some() && before.valid(APP));
    assert_ne!(before, read(&r, &EpicInstall::Missing).unwrap());
    assert_eq!(read(&r, &client("1", &["FortniteBR"])), Err(VERIFY));
    assert_eq!(read(&r, &client("2", &[])), Err(VERIFY));
    assert_eq!(read(&r, &EpicInstall::Inactive), Err(EXTERNAL));
    let repair = Packages::from_installation(APP, dir, Some(&r), client("2", &[])).unwrap();
    assert_eq!(repair.excluded, excluded);
    assert_eq!(checked.require_same_selection(&repair), Err(CHANGED));
    assert_eq!(read(&r, &EpicInstall::Elsewhere), Err(EXTERNAL));
    assert_eq!(
        Packages::from_installation(APP, dir, Some(&r), EpicInstall::Elsewhere),
        Err(CHANGED)
    );
    for dropped in [EpicInstall::Missing, EpicInstall::Elsewhere] {
        if matches!(dropped, EpicInstall::Elsewhere) {
            r.epic_packages.detach_after_move();
            assert!(read(&r, &dropped).is_ok());
        }
        r.epic_packages = Packages::from_installation(APP, dir, Some(&r), dropped).unwrap();
        assert_eq!(r.epic_packages.excluded, excluded);
        assert!(r.epic_packages.external.is_none());
        assert_eq!(read(&r, &stale()), Err(VERIFY));
        r.epic_packages = Packages::from_installation(APP, dir, Some(&r), stale()).unwrap();
        assert_eq!(r.epic_packages.excluded, excluded);
    }
}

#[test]
fn epic_existing_record_unverified_import_does_not_enable_the_picker() {
    let dir = Path::new("Game");
    let mut r = record(dir);
    r.index.clear();
    r.transaction.clear();
    r.epic_packages =
        Packages::from_installation(APP, dir, None, client("1", &["FortniteBR"])).unwrap();
    assert!(r.epic_packages.requested.contains("FortniteBR"));
    assert_eq!(
        Baseline::with_source(APP, dir, Some(&r), &client("1", &["FortniteBR"])),
        Err(VERIFY)
    );
    let old_stamp = r.epic_packages.external.as_ref().unwrap();
    assert_ne!(
        ownership::source(APP, Path::new("Other"), &client("1", &["FortniteBR"])).as_ref(),
        Some(old_stamp)
    );
}
