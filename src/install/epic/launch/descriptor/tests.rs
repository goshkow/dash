use super::*;
use crate::install::{epic::VerifiedImage, storage};
use egs_api::api::types::{
    asset_manifest::Manifest,
    download_manifest::{FileChunkPart, FileManifestList},
};
use sha1::{Digest, Sha1};
use std::path::PathBuf;

const APP: &str = "sandbox:item:artifact";
const EXE: &[u8] = b"inert fixture";

fn reuse(meta: &AssetManifest, app: &str, account: &str, dir: &Path) -> Option<Descriptor> {
    reuse_before(meta, app, account, dir, Deadline::start(), None)
}

fn build() -> Vec<u8> {
    let id = "00000001000000020000000300000004";
    let hash = format!("{:x}", Sha1::digest(EXE));
    DownloadManifest {
        manifest_file_version: 18,
        app_name_string: "Internal".into(),
        build_version_string: "v1".into(),
        launch_exe_string: "Bin/Game.exe".into(),
        launch_command: "-windowed".into(),
        data_group_list: [(id.into(), 7)].into(),
        chunk_hash_list: [(id.into(), 123)].into(),
        chunk_sha_list: Some([(id.into(), hash.clone())].into()),
        chunk_filesize_list: [(id.into(), EXE.len() as u128)].into(),
        file_manifest_list: vec![FileManifestList {
            filename: "Bin/Game.exe".into(),
            file_hash: hash,
            file_chunk_parts: vec![FileChunkPart {
                guid: id.into(),
                offset: 0,
                size: EXE.len() as u128,
                link: None,
            }],
        }],
        custom_fields: Some(Default::default()),
        ..Default::default()
    }
    .to_vec()
}

fn advertised(app: &str, version: &str, bytes: &[u8]) -> AssetManifest {
    AssetManifest {
        elements: vec![Element {
            app_name: app.rsplit_once(':').unwrap().1.into(),
            build_version: version.into(),
            hash: format!("{:x}", Sha1::digest(bytes)),
            manifests: vec![Manifest {
                uri: "https://cdn.epicgames.com/builds/game.manifest"
                    .parse()
                    .unwrap(),
                query_params: vec![],
            }],
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[test]
fn install_cache_requires_a_fresh_matching_grant_and_uses_its_current_mirror() {
    let cache = tempfile::tempdir().unwrap();
    let raw = build();
    let mut meta = advertised(APP, "v1", &raw);
    let owner = "install-cache-owner";
    let key = pending::key(Some(owner), APP, &meta.elements[0]).unwrap();
    let read = |asset: &Element, account| {
        let current = pending::key(Some(account), APP, asset)?;
        let bytes = cached_bytes(cache.path(), &current, Deadline::start())?;
        let uri = source_url(asset.manifests.first()?.uri.clone())?;
        let (manifest, _, _) = checked_selected_manifest(
            &bytes,
            &asset.app_name,
            asset,
            uri,
            Mode::Existing(&Packages::default()),
        )
        .ok()??;
        Some(manifest)
    };
    disk::put(cache.path(), &key, b"wrong bytes").unwrap();
    assert!(read(&meta.elements[0], owner).is_none());
    disk::put(cache.path(), &key, &raw).unwrap();
    assert!(read(&meta.elements[0], "other").is_none());
    assert!(read(&advertised(APP, "v2", &raw).elements[0], owner).is_none());
    assert!(read(&advertised(APP, "v1", b"new data").elements[0], owner).is_none());
    meta.elements[0].manifests[0].uri =
        "https://cdn.epicgames.com/current/data.manifest?token=temporary"
            .parse()
            .unwrap();
    let m = read(&meta.elements[0], owner).unwrap();
    assert_eq!(
        m.custom_fields.unwrap()["SourceURL"],
        "https://cdn.epicgames.com/current"
    );
}

#[test]
fn dash_install_without_egstore_reuses_disk_only_after_a_matching_fresh_grant() {
    let tmp = tempfile::tempdir().unwrap();
    let game = tmp.path().join("game");
    let cache = tmp.path().join("cache");
    fs::create_dir_all(game.join("Bin")).unwrap();
    let raw = build();
    let meta = advertised(APP, "v1", &raw);
    let owner = "isolated-disk-test";
    let key = pending::key(Some(owner), APP, &meta.elements[0]).unwrap();
    let launch = |grant: &AssetManifest, id: &str, user: &str| {
        reuse_before(grant, id, user, &game, Deadline::start(), Some(&cache))
    };
    assert!(launch(&meta, APP, owner).is_none());
    // A forged file with the exact cache name must still pass Epic's digest.
    let mut altered = raw.clone();
    altered[0] ^= 1;
    disk::put(&cache, &key, &altered).unwrap();
    assert!(launch(&meta, APP, owner).is_none());
    disk::put(&cache, &key, &raw).unwrap();
    assert_eq!(fs::read(disk::lookup(&cache, &key).unwrap()).unwrap(), raw);
    for in_memory in [false, true] {
        assert!(launch(&AssetManifest::default(), APP, owner).is_none());
        assert!(launch(&meta, APP, "different").is_none());
        assert!(launch(&meta, "sandbox:other:artifact", owner).is_none());
        assert!(launch(&advertised(APP, "v2", &raw), APP, owner).is_none());
        assert!(launch(&advertised(APP, "v1", b"different"), APP, owner).is_none());
        assert!(reuse_before(
            &meta,
            APP,
            owner,
            &game,
            Deadline(Instant::now()),
            Some(&cache)
        )
        .is_none());
        if in_memory {
            fs::remove_file(disk::lookup(&cache, &key).unwrap()).unwrap();
        }
        let info = launch(&meta, APP, owner).expect("matched grant");
        let path = info.entry.validate().unwrap();
        fs::write(game.join(&path), vec![0; EXE.len()]).unwrap();
        assert!(VerifiedImage::verify(
            &game,
            path.clone(),
            info.size,
            &info.hash,
            Deadline::start()
        )
        .is_err());
        fs::write(game.join(&path), EXE).unwrap();
        assert!(
            VerifiedImage::verify(&game, path, info.size, &info.hash, Deadline::start()).is_ok()
        );
    }
}

#[test]
fn launch_cache_is_bounded_and_rejects_expired_shared_or_invalid_paths() {
    use std::time::SystemTime;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let key = "a".repeat(64);
    let foreign = root.join("foreign.manifest");
    fs::write(&foreign, b"preserve").unwrap();
    for invalid in ["../escape", r"..\escape", "./file", "abc", &"G".repeat(64)] {
        assert!(disk::put(root, invalid, b"data").is_none());
        assert!(disk::lookup(root, invalid).is_none());
    }
    disk::put(root, &key, b"old").unwrap();
    let path = disk::lookup(root, &key).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(4 * 86400))
        .unwrap();
    assert!(disk::lookup(root, &key).is_none() && path.exists());
    disk::put(root, &"b".repeat(64), b"other").unwrap();
    assert!(!path.exists());
    fs::hard_link(&foreign, &path).unwrap();
    assert!(disk::lookup(root, &key).is_none());
    assert!(disk::put(root, &key, b"new").is_none());
    assert_eq!(fs::read(&path).unwrap(), b"preserve");
    fs::remove_file(&path).unwrap();
    for i in 0..34 {
        disk::put(root, &format!("{i:064x}"), b"small").unwrap();
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 33);
    assert_eq!(fs::read(&foreign).unwrap(), b"preserve");
}

#[test]
fn matching_local_build_only_skips_the_cdn_not_the_executable_check() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path();
    let store = game.join(".egstore");
    fs::create_dir(&store).unwrap();
    let path = store.join("fixture.manifest");
    let bytes = build();
    let meta = advertised(APP, "v1", &bytes);
    fs::write(&path, b"wrong bytes").unwrap();
    assert!(reuse(&meta, APP, "owner1", game).is_none());
    fs::write(&path, &bytes).unwrap();
    assert!(reuse(&advertised(APP, "v2", &bytes), APP, "owner1", game).is_none());
    let info = reuse(&meta, APP, "owner1", game).expect("authorized local version");
    assert_eq!(info.entry.args, "-windowed");
    fs::remove_file(path).unwrap();
    assert!(reuse(&meta, APP, "owner1", game).as_ref() == Some(&info));
    assert!(reuse(&meta, APP, "owner2", game).is_none());
    assert!(reuse(&meta, "sandbox:other:artifact", "owner1", game).is_none());
    assert!(reuse(&advertised(APP, "v1", b"changed"), APP, "owner1", game).is_none());
    assert!(reuse(&AssetManifest::default(), APP, "owner1", game).is_none());
    let mut invalid = meta.clone();
    invalid.elements[0].manifests[0].uri = "https://example.org/build".parse().unwrap();
    assert!(reuse(&invalid, APP, "owner1", game).is_none());

    let rel = info.entry.validate().unwrap();
    fs::create_dir(game.join("Bin")).unwrap();
    fs::write(game.join(&rel), vec![0; EXE.len()]).unwrap();
    assert!(
        VerifiedImage::verify(game, rel.clone(), info.size, &info.hash, Deadline::start()).is_err()
    );
    fs::write(game.join(&rel), EXE).unwrap();
    assert!(VerifiedImage::verify(game, rel, info.size, &info.hash, Deadline::start()).is_ok());
}

#[test]
fn latest_matching_manifest_survives_old_patch_directory_entries() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join(".egstore");
    fs::create_dir(&store).unwrap();
    for i in 0..10 {
        let path = store.join(format!("{i}.manifest"));
        fs::write(&path, b"old build").unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
    }
    let raw = build();
    let meta = advertised(APP, "v1", &raw);
    fs::write(store.join("new.MANIFEST"), raw).unwrap();
    let url = &meta.elements[0].manifests[0].uri;
    assert!(local(dir.path(), &meta.elements[0], url, Deadline::start()).is_some());
    fs::write(store.join("new.MANIFEST"), b"new but unrelated").unwrap();
    assert!(local(dir.path(), &meta.elements[0], url, Deadline::start()).is_none());
}

#[test]
fn expired_launch_cannot_reuse_local_or_cached_manifest_or_verify_image() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path();
    let store = game.join(".egstore");
    fs::create_dir(&store).unwrap();
    let bytes = build();
    let meta = advertised(APP, "v1", &bytes);
    fs::write(store.join("fixture.manifest"), bytes).unwrap();
    let expired = Deadline(Instant::now());
    assert!(reuse_before(&meta, APP, "timed-out", game, expired, None).is_none());
    let info = reuse(&meta, APP, "timed-out", game).unwrap();
    assert!(reuse_before(&meta, APP, "timed-out", game, expired, None).is_none());
    let rel = info.entry.validate().unwrap();
    fs::create_dir(game.join("Bin")).unwrap();
    fs::write(game.join(&rel), EXE).unwrap();
    assert_eq!(
        VerifiedImage::verify(game, rel, info.size, &info.hash, expired).err(),
        Some(super::super::TIMEOUT)
    );
}

#[test]
fn imported_manifest_may_not_follow_a_shared_link_or_use_a_forged_hash() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join(".egstore");
    fs::create_dir(&store).unwrap();
    let bytes = build();
    let shared = dir.path().join("shared");
    fs::write(&shared, &bytes).unwrap();
    fs::hard_link(shared, store.join("link.manifest")).unwrap();
    let mut meta = advertised(APP, "v1", &bytes);
    assert!(reuse(&meta, APP, "link-check", dir.path()).is_none());
    meta.elements[0].hash.clear();
    assert!(reuse(&meta, APP, "link-check", dir.path()).is_none());
}

#[test]
#[ignore = "read-only check of an installed .egstore file against a fixture asset response"]
fn local_epic_buildpatch_manifest_launch_plan() {
    let app = std::env::var("DASH_EPIC_APP").unwrap();
    let dir = PathBuf::from(std::env::var_os("DASH_EPIC_DIR").unwrap());
    storage::check_root(&dir).unwrap();
    let path = PathBuf::from(std::env::var_os("DASH_EPIC_MANIFEST").unwrap());
    let version = std::env::var("DASH_EPIC_BUILD_VERSION").unwrap();
    let mut raw = Vec::new();
    partial_file(&path, false)
        .unwrap()
        .unwrap()
        .take(MAX_MANIFEST as u64 + 1)
        .read_to_end(&mut raw)
        .unwrap();
    assert!(raw.len() <= MAX_MANIFEST);
    let meta = advertised(&app, &version, &raw);
    let info = reuse(&meta, &app, "fixture", &dir).expect("found matching .egstore descriptor");
    // Length alone misses a modified launcher or a stale digest. Run the
    // same image checks and argument construction as prepare_game, stopping
    // before spawn. No Epic account, network access or live code is needed.
    let paths = info.entry.resolve(&dir).expect("installed executable");
    let image = VerifiedImage::verify(
        &dir,
        info.entry.validate().unwrap(),
        info.size,
        &info.hash,
        Deadline::start(),
    )
    .expect("installed executable matches BuildPatch digest");
    let command = super::super::Options::parse(None, "")
        .unwrap()
        .command(
            paths,
            &info.entry.args,
            &app,
            "fixture",
            Some("Fixture Player"),
            "fixture-only",
        )
        .expect("Epic launch command");
    assert_eq!(
        command.get_current_dir(),
        Path::new(command.get_program()).parent()
    );
    image.current().expect("verified image unchanged before spawn");
    assert!(reuse(&meta, &app, "fixture", &dir).as_ref() == Some(&info));
}
