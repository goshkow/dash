use super::*;
use crate::install::{
    epic::{checked_manifest, decode_chunk, install_size, tests::encoded_chunk, word, InstallHint},
    tests::progress,
};
use egs_api::api::types::asset_manifest::Element;
use sha1::{Digest, Sha1};

const ID: &str = "00000001000000020000000300000004";
const DATA: &[u8] = b"game bytes";

fn tagged_body(tags: &[&[&str]]) -> Vec<u8> {
    tagged_files(tags, false)
}

fn tagged_files(tags: &[&[&str]], include_exe: bool) -> Vec<u8> {
    fn string(out: &mut Vec<u8>, s: &str) {
        out.extend((s.len() as u32 + 1).to_le_bytes());
        out.extend(s.as_bytes());
        out.push(0);
    }
    let mut payload = body(21);
    let meta = word(&payload, 0).unwrap() as usize;
    let start = meta + word(&payload, meta).unwrap() as usize;
    let end = start + word(&payload, start).unwrap() as usize;
    let mut list = vec![0; 5];
    list.extend((tags.len() as u32).to_le_bytes());
    for i in 0..tags.len() {
        if include_exe && i == 0 {
            string(&mut list, "Game.exe");
        } else {
            string(&mut list, &format!("File{i}"));
        }
    }
    list.extend(vec![0; tags.len() * 4]); // no symlinks
    for _ in tags {
        list.extend(Sha1::digest(DATA));
    }
    list.extend(vec![0; tags.len()]); // no file flags
    for row in tags {
        list.extend((row.len() as u32).to_le_bytes());
        for tag in *row {
            string(&mut list, tag);
        }
    }
    for _ in tags {
        for field in [1u32, 28, 1, 2, 3, 4, 0, DATA.len() as u32] {
            list.extend(field.to_le_bytes());
        }
    }
    let len = list.len() as u32;
    list[..4].copy_from_slice(&len.to_le_bytes());
    payload.splice(start..end, list);
    payload
}

#[test]
fn fresh_picker_retains_launch_unknown_shared_and_new_mandatory_files() {
    use crate::install::epic::selection::Mode;
    let app = "ns:item:Ginger";
    let dir = std::path::Path::new(r"D:\Games\Example");
    let tags: &[&[&str]] = &[
        &["voice_ko_kr"],
        &["voice_ko_kr"],
        &["voice_ru_ru"],
        &["voice_it_it"],
        &["voice_it_it", "voice_ru_ru", "voice_ru_ru"],
        &["voice_ru_ru", "mandatory"],
        &[""],
        &[],
    ];
    let bytes = wrap(&tagged_files(tags, true), 21, true);
    let hash = format!("{:x}", Sha1::digest(&bytes));
    let (_, _, mut selection) = Mode::Inspect(app, dir)
        .read(&bytes, "Ginger", &hash)
        .unwrap()
        .unwrap();
    let mut c = selection.take().unwrap();
    // All eight files reference parts of the very same encoded chunk.
    assert_eq!(c.download_bytes(), Some(1234));
    let unit = DATA.len() as u64;
    assert_eq!(c.tags(), &["it", "ru"]);
    assert_eq!(c.full(), 8 * unit);
    assert_eq!(c.base(), 5 * unit);
    assert_eq!(c.delta(0), unit);
    assert_eq!(c.linked(0), None);
    assert!(c.toggle(0));
    assert_eq!(c.delta(1), 2 * unit);
    assert!(!c.toggle(99));
    let choice = c.choice().unwrap();
    assert!(choice.suitable(app, dir));
    assert!(!choice.suitable("other:item:Ginger", dir));
    assert!(!choice.suitable(app, std::path::Path::new(r"E:\Games\Example")));
    let mode = Mode::Confirmed(&choice);
    assert!(matches!(
        mode.read(&bytes, "Ginger", &"0".repeat(40)),
        Err(CHANGED)
    ));
    let (m, published, _) = mode.read(&bytes, "Ginger", &hash).unwrap().unwrap();
    assert_eq!(m.file_manifest_list.len(), 7);
    assert!(!m.file_manifest_list.iter().any(|f| f.filename == "File3"));
    published
        .require_same_selection(&Packages::default())
        .unwrap();
    let stored: Packages =
        serde_json::from_slice(&serde_json::to_vec(&published).unwrap()).unwrap();
    assert_eq!(published.require_same_selection(&stored), Err(CHANGED));
    stored.require_same_selection(&stored).unwrap();
    let mut next = tags.to_vec();
    next.push(&["added"]);
    let updated = wrap(&tagged_files(&next, true), 21, true);
    let (after, _, _) = Mode::Existing(&stored)
        .read(&updated, "Ginger", "v2")
        .unwrap()
        .unwrap();
    assert_eq!(after.file_manifest_list.len(), 8);
    assert!(after
        .file_manifest_list
        .iter()
        .any(|f| f.filename == "File8"));
    assert!(matches!(
        Mode::Existing(&stored).read(&wrap(&body(21), 21, true), "Ginger", "v3"),
        Err(CHANGED)
    ));
    // Unknown applications never inherit another title's package rules.
    let (_, _, other) = Mode::Inspect("ns:item:Other", dir)
        .read(&bytes, "Other", &hash)
        .unwrap()
        .unwrap();
    let other = other.unwrap();
    assert!(other.tags().is_empty());
    assert_eq!(other.base(), 8 * unit);
    assert!(other.choice().unwrap().suitable("ns:item:Other", dir));
}

#[test]
fn installed_picker_reuses_files_and_publishes_only_the_new_selection() {
    use crate::install::epic::selection::{Mode, Snapshot};
    let app = "ns:item:Fortnite";
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let raw = wrap(
        &tagged_files(
            &[
                &[],
                &["FortniteBRHighOptionalInstall"],
                &["FortniteBREpicOptionalInstall"],
                &["FortniteBROnDemand"],
                &["UnknownOptional"],
            ],
            true,
        ),
        21,
        true,
    );
    let hash = format!("{:x}", Sha1::digest(&raw));
    let read = |mode: Mode<'_>| mode.read(&raw, "Fortnite", &hash).unwrap().unwrap();
    let (all, _, _) = read(Mode::Inspect(app, dir));
    for file in &all.file_manifest_list {
        std::fs::write(dir.join(&file.filename), DATA).unwrap();
    }
    let previous = Snapshot::fixture(dir, Packages::default(), &all);
    let mut c = read(Mode::Installed(app, dir, &previous)).2.unwrap();
    assert!(!c.valid());
    assert_eq!(c.installed_bytes(), Some(c.full()));
    assert!(c.toggle(0));
    assert!(!c.enabled(0) && !c.enabled(1) && c.enabled(2));
    let remove = c.choice().unwrap();
    assert!(remove.is_change() && remove.suitable(app, dir));
    assert_eq!(remove.required(), 0);
    let (reduced, packages, _) = read(Mode::Confirmed(&remove));
    assert!(packages.is_change() && !packages.fresh);
    assert_eq!(reduced.file_manifest_list.len(), 3);
    let saved: Packages = serde_json::from_slice(&serde_json::to_vec(&packages).unwrap()).unwrap();
    assert!(!saved.is_change() && !saved.fresh);
    let (updated, _, _) = read(Mode::Existing(&saved));
    assert_eq!(updated.file_manifest_list.len(), 3);
    let current = Snapshot::fixture(dir, saved, &updated);
    let mut c = read(Mode::Installed(app, dir, &current)).2.unwrap();
    assert!(!c.valid() && !c.enabled(0) && !c.enabled(1) && c.enabled(2));
    assert!(c.toggle(1));
    // Two newly requested files share one chunk even though they are in different groups.
    assert_eq!(c.download_bytes(), Some(1234));
    let add = c.choice().unwrap();
    assert!(add.suitable(app, dir));
    assert_eq!(add.required(), 2 * DATA.len() as u64);
    let (restored, packages, _) = read(Mode::Confirmed(&add));
    assert_eq!(restored.file_manifest_list.len(), 5);
    assert!(packages.is_change() && packages.is_empty());
}

#[test]
fn verified_import_can_change_optional_groups_after_egl_is_gone() {
    use crate::install::epic::selection::{Choice, Mode, Snapshot};
    let app = "ns:item:Fortnite";
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let raw = wrap(
        &tagged_files(
            &[
                &[],
                &["FortniteBR"],
                &["FortniteBRHighOptionalInstall"],
                &["FortniteBREpicOptionalInstall"],
                &["FortniteBROnDemand"],
                &["FortniteBROnDemand", "FortniteBRHighOptionalInstall"],
            ],
            true,
        ),
        21,
        true,
    );
    let hash = format!("{:x}", Sha1::digest(&raw));
    let read = |mode: Mode<'_>| mode.read(&raw, "Fortnite", &hash);
    let original = Packages {
        requested: ["FortniteBR".into(), "FortniteBROnDemand".into()].into(),
        ..Default::default()
    };
    let (old, saved, _) = read(Mode::Existing(&original)).unwrap().unwrap();
    assert_eq!(old.file_manifest_list.len(), 4);
    for file in &old.file_manifest_list {
        std::fs::write(dir.join(&file.filename), DATA).unwrap();
    }
    let previous = Snapshot::fixture(dir, saved.clone(), &old);
    let mut c = read(Mode::Installed(app, dir, &previous))
        .unwrap()
        .unwrap()
        .2
        .unwrap();
    assert!(!c.changed() && !c.enabled(0) && !c.enabled(1) && c.enabled(2));
    assert!(c.toggle(1));
    assert_eq!(c.required(), 2 * DATA.len() as u64);
    let serialized = serde_json::to_string(&c.choice().unwrap()).unwrap();
    assert!(!serialized.contains("FortniteBROnDemand"));
    let choice: Choice = serde_json::from_str(&serialized).unwrap();
    assert!(choice.suitable(app, dir));
    let (full, changed, _) = read(Mode::Confirmed(&choice)).unwrap().unwrap();
    assert_eq!(full.file_manifest_list.len(), 6);
    assert!(changed.is_change() && changed.is_empty());

    // Even an identical layout and byte count cannot prove a different
    // build, and a missing installed file requires repair first.
    let mut stale = old;
    stale.build_version_string.push('2');
    let previous = Snapshot::fixture(dir, saved.clone(), &stale);
    assert!(read(Mode::Installed(app, dir, &previous)).is_err());
    stale.build_version_string.pop();
    std::fs::remove_file(dir.join("File1")).unwrap();
    let previous = Snapshot::fixture(dir, saved, &stale);
    assert!(read(Mode::Installed(app, dir, &previous)).is_err());
}

#[test]
fn inherited_partial_group_cannot_silently_change_the_installed_files() {
    use crate::install::epic::selection::{Mode, Snapshot};
    let app = "ns:item:Fortnite";
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let raw = wrap(
        &tagged_files(
            &[
                &[],
                &["FortniteBRHighOptionalInstall"],
                &["FortniteBROptional"],
            ],
            true,
        ),
        21,
        true,
    );
    let hash = format!("{:x}", Sha1::digest(&raw));
    let original = Packages {
        requested: ["FortniteBRHighOptionalInstall".into()].into(),
        ..Default::default()
    };
    let (old, saved, _) = Mode::Existing(&original)
        .read(&raw, "Fortnite", &hash)
        .unwrap()
        .unwrap();
    assert_eq!(old.file_manifest_list.len(), 2);
    for file in &old.file_manifest_list {
        std::fs::write(dir.join(&file.filename), DATA).unwrap();
    }
    let previous = Snapshot::fixture(dir, saved, &old);
    assert!(Mode::Installed(app, dir, &previous)
        .read(&raw, "Fortnite", &hash)
        .is_err());
}

#[test]
fn installed_picker_credits_only_unshared_partial_space_once() {
    use crate::install::{epic::selection::Mode, epic::selection::Snapshot, transaction, Target};
    use std::fs;
    let app = "ns:item:Fortnite";
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let raw = wrap(
        &tagged_files(
            &[
                &[],
                &["FortniteBRHighOptionalInstall"],
                &["FortniteBRHighOptionalInstall"],
            ],
            true,
        ),
        21,
        true,
    );
    let hash = format!("{:x}", Sha1::digest(&raw));
    let read = |mode: Mode<'_>| mode.read(&raw, "Fortnite", &hash).unwrap().unwrap();
    let mut first = read(Mode::Inspect(app, dir)).2.unwrap();
    first.all(false);
    let (mut original, saved, _) = read(Mode::Confirmed(&first.choice().unwrap()));
    assert_eq!(original.file_manifest_list.len(), 1);
    // The next build changed only the case of the launcher's filename.
    original.file_manifest_list[0].filename = "game.EXE".into();
    fs::write(dir.join("game.EXE"), DATA).unwrap();
    let snapshot = Snapshot::fixture(dir, saved, &original);
    let mode = Mode::Installed(app, dir, &snapshot);
    let stage = transaction::stage(dir, &Target::Epic(app.into())).unwrap();
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("Game.exe"), DATA).unwrap(); // base already counted
    fs::write(stage.join("File1"), &DATA[..3]).unwrap();
    fs::write(stage.join("File2"), [1; 100]).unwrap(); // credit capped at target size
    let mut next = read(mode).2.unwrap();
    assert_eq!(next.required(), 0);
    assert_eq!(next.download_bytes(), Some(0));
    next.all(true);
    assert_eq!(next.download_bytes(), None);
    let choice = next.choice().unwrap();
    assert_eq!(choice.required(), DATA.len() as u64 - 3);
    assert!(choice.suitable(app, dir));
    assert_eq!(read(Mode::Confirmed(&choice)).0.file_manifest_list.len(), 3);
    assert_eq!(fs::read(stage.join("File2")).unwrap(), [1; 100]);
    fs::hard_link(stage.join("File1"), dir.join("Other")).unwrap();
    assert!(mode.read(&raw, "Fortnite", &hash).is_err());
    assert_eq!(fs::read(dir.join("Other")).unwrap(), &DATA[..3]);
}

#[test]
fn fortnite_quality_tiers_cannot_drop_required_high_assets() {
    use crate::install::epic::selection::Mode;
    let bytes = wrap(
        &tagged_files(
            &[
                &[],
                &["FortniteBR"],
                &["FortniteBRHighOptionalInstall"],
                &["FortniteBREpicOptionalInstall"],
                &["FortniteBROnDemand"],
                &["UnknownOptional"],
            ],
            true,
        ),
        21,
        true,
    );
    let hash = format!("{:x}", Sha1::digest(&bytes));
    let (_, _, picker) = Mode::Inspect("ns:item:Fortnite", std::path::Path::new("tmp"))
        .read(&bytes, "Fortnite", &hash)
        .unwrap()
        .unwrap();
    let mut c = picker.unwrap();
    assert_eq!(c.tags(), &["high_assets", "epic_assets", "streamed"]);
    assert_eq!(c.delta(0), 2 * DATA.len() as u64);
    assert_eq!(c.linked(0), Some(c.label(1)));
    c.toggle(0);
    assert!(!c.enabled(1));
    assert_eq!(c.linked(0), None);
    assert_eq!(c.linked(1), Some(c.label(0)));
    c.all(false);
    assert_eq!(c.bytes(), 3 * DATA.len() as u64);
    c.toggle(1);
    assert!(c.enabled(0));
    assert_eq!(c.bytes(), 5 * DATA.len() as u64);
    assert_eq!(
        Mode::Confirmed(&c.choice().unwrap())
            .read(&bytes, "Fortnite", &hash)
            .unwrap()
            .unwrap()
            .0
            .file_manifest_list
            .len(),
        5
    );
}

fn selected(data: &[u8], tags: &[&str]) -> Option<Vec<String>> {
    let tags = tags.iter().map(|t| t.to_string()).collect();
    Some(
        plan(
            data,
            &Packages {
                requested: tags,
                ..Default::default()
            },
        )
        .ok()??
        .0
        .file_manifest_list
        .into_iter()
        .map(|f| f.filename)
        .collect(),
    )
}

#[test]
fn selected_install_keeps_common_files_and_matches_any_named_tag() {
    let bytes = wrap(
        &tagged_body(&[&[], &["HD"], &["ru", "de"], &["", "HD"], &["de", "HD"]]),
        21,
        true,
    );
    assert_eq!(parse(&bytes).unwrap().file_manifest_list.len(), 5);
    assert_eq!(
        selected(&bytes, &["ru"]).unwrap(),
        ["File0", "File2", "File3"]
    );
    assert_eq!(
        selected(&bytes, &["HD", "ru", ""]).unwrap(),
        ["File0", "File1", "File2", "File3", "File4"]
    );
    assert_eq!(selected(&bytes, &[]).unwrap().len(), 5);
    assert_eq!(selected(&bytes, &[""]).unwrap(), ["File0", "File3"]);
    assert!(selected(&bytes, &["missing"]).is_none());
    let untagged = wrap(&tagged_body(&[&[], &[""]]), 21, false);
    assert_eq!(selected(&untagged, &["old"]).unwrap(), ["File0", "File1"]);
}

#[test]
fn missing_previously_matched_component_is_not_a_valid_partial_update() {
    let first = wrap(&tagged_body(&[&[], &["HD"], &["ru"]]), 21, true);
    let next = wrap(&tagged_body(&[&[], &["HD"], &["new_voice"]]), 21, true);
    let mut options = Packages::default();
    options.requested = ["", "HD", "ru", "unused"].map(String::from).into();
    let (game, installed) = plan(&first, &options).unwrap().unwrap();
    assert_eq!(game.file_manifest_list.len(), 3);
    assert_eq!(installed.confirmed, ["HD", "ru"].map(String::from).into());
    assert_eq!(plan(&next, &installed), Err(CHANGED));
    // A package can be dropped intentionally in the source installation.
    let mut changed = installed;
    changed.requested.remove("ru");
    changed.confirmed.remove("ru");
    let (game, _) = plan(&next, &changed).unwrap().unwrap();
    assert_eq!(game.file_manifest_list.len(), 2);
    changed.requested.remove("HD");
    changed.confirmed.clear();
    assert_eq!(plan(&next, &changed), Err(CHANGED));
    assert_eq!(plan(b"broken", &options), Ok(None));
}

#[test]
fn unselected_packages_must_still_have_valid_tags_and_parts() {
    let mut payload = tagged_body(&[&[], &["HD"]]);
    // The last file ends just before the nine-byte custom fields block.
    let last = payload.len() - 13;
    payload[last..last + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(selected(&wrap(&payload, 21, true), &[""]).is_none());
    assert!(selected(&wrap(&tagged_body(&[&[], &["bad\0tag"]]), 21, true), &[""]).is_none());
    assert!(selected(&wrap(&tagged_body(&[&["HD"]]), 21, true), &[""]).is_none());
}

#[test]
fn json_selection_distinguishes_omitted_empty_and_malformed_tag_lists() {
    let file = |name: &str| serde_json::json!({"Filename":name,"FileHash":"000".repeat(20),"FileChunkParts":[]});
    let mut data = serde_json::json!({
        "ManifestFileVersion":"012000000000","bIsFileData":false,"AppID":"000000000000",
        "AppNameString":"Game","BuildVersionString":"1","LaunchExeString":"Game.exe",
        "LaunchCommand":"","PrereqName":"","PrereqPath":"","PrereqArgs":"",
        "FileManifestList":[file("base"),file("extra"),file("lang"),file("common")],
        "ChunkHashList":{},"DataGroupList":{},"ChunkFilesizeList":{}
    });
    data["FileManifestList"][1]["InstallTags"] = serde_json::json!(["HD"]);
    data["FileManifestList"][2]["InstallTags"] = serde_json::json!(["de", "ru"]);
    data["FileManifestList"][3]["InstallTags"] = serde_json::json!([]);
    let raw = serde_json::to_vec(&data).unwrap();
    assert_eq!(parse(&raw).unwrap().file_manifest_list.len(), 4);
    assert_eq!(selected(&raw, &["ru"]).unwrap(), ["base", "lang", "common"]);
    assert_eq!(selected(&raw, &[]).unwrap().len(), 4);
    assert_eq!(selected(&raw, &[""]).unwrap(), ["base", "common"]);
    let mut broken = data.clone();
    broken["FileManifestList"][1]["SymlinkTarget"] = "other".into();
    assert!(selected(&serde_json::to_vec(&broken).unwrap(), &["ru"]).is_none());
    let mut broken = data.clone();
    broken["FileManifestList"][1]["FileChunkParts"] =
        serde_json::json!([{"Guid":ID,"Offset":"000000000000","Size":"004000000000"}]);
    assert!(selected(&serde_json::to_vec(&broken).unwrap(), &["ru"]).is_none());
    data["FileManifestList"][1]["InstallTags"] = serde_json::json!(["HD", 7]);
    assert!(selected(&serde_json::to_vec(&data).unwrap(), &["ru"]).is_none());
}

// One file, one chunk. The SDK writer repeats the version in the BuildId
// slot, unlike real assets. Give those fields different values on the wire.
fn body(level: u32) -> Vec<u8> {
    let hash = format!("{:x}", Sha1::digest(DATA));
    let legacy = DownloadManifest {
        manifest_file_version: level.into(),
        app_name_string: "Game".into(),
        build_version_string: "v1.5".into(),
        launch_exe_string: "Game.exe".into(),
        data_group_list: [(ID.to_owned(), 7)].into(),
        chunk_hash_list: [(ID.to_owned(), 123)].into(),
        chunk_sha_list: Some([(ID.to_owned(), hash.clone())].into()),
        chunk_filesize_list: [(ID.to_owned(), DATA.len() as u128)].into(),
        file_manifest_list: vec![FileManifestList {
            filename: "Game.exe".into(),
            file_hash: hash,
            file_chunk_parts: vec![FileChunkPart {
                guid: ID.into(),
                offset: 0,
                size: DATA.len() as u128,
                link: None,
            }],
        }],
        custom_fields: Some(Default::default()),
        ..Default::default()
    }
    .to_vec();
    let mut body = reader::payload(&legacy, MAX_MANIFEST, 21)
        .unwrap()
        .into_owned();
    let meta = word(&body, 0).unwrap() as usize;
    body[meta - 5..meta - 1].copy_from_slice(b"id42");
    // The test SDK writer uses one length for both fields. Keep the decoded
    // window intact and give the encoded size its own distinct value.
    let tail = meta + word(&body, meta).unwrap() as usize;
    body[tail - 8..tail].copy_from_slice(&1234u64.to_le_bytes());
    if level >= 22 {
        let section = word(&body, meta).unwrap();
        let end = meta + section as usize;
        body[meta..meta + 4].copy_from_slice(&(section + 36).to_le_bytes());
        body.splice(end..end, [0; 36]);
    }
    body
}

#[test]
fn fortnite_v21_accepts_v3_custom_fields_without_relaxing_the_file_list() {
    let mut payload = body(21);
    let mut off = 0;
    for _ in 0..3 {
        off += word(&payload, off).unwrap() as usize;
    }
    assert_eq!(word(&payload, off), Some(9));
    payload[off + 4] = 3;
    let manifest = parse(&wrap(&payload, 21, true)).unwrap();
    assert_eq!(manifest.build_version_string, "v1.5");
    assert_eq!(manifest.file_manifest_list.len(), 1);
    let mut custom = payload.clone();
    custom[off + 5..off + 9].copy_from_slice(&1u32.to_le_bytes());
    assert!(parse(&wrap(&custom, 21, true)).is_none());
    custom.extend(2i32.to_le_bytes());
    custom.extend(b"k\0");
    custom.extend((-2i32).to_le_bytes());
    custom.extend(b"x\0\0\0");
    custom[off..off + 4].copy_from_slice(&23u32.to_le_bytes());
    assert!(parse(&wrap(&custom, 21, true)).is_some());
    *custom.last_mut().unwrap() = 1;
    assert!(parse(&wrap(&custom, 21, true)).is_none());
    payload.pop();
    assert!(parse(&wrap(&payload, 21, true)).is_none());
    payload[off..off + 4].copy_from_slice(&8u32.to_le_bytes());
    assert!(parse(&wrap(&payload, 21, true)).is_none());
    payload.truncate(off + 6);
    payload[off..off + 4].copy_from_slice(&6u32.to_le_bytes());
    assert!(parse(&wrap(&payload, 21, true)).is_none());
    payload[off + 4] = 0;
    assert!(parse(&wrap(&payload, 21, true)).is_some());
    payload[off + 5] = 1;
    assert!(parse(&wrap(&payload, 21, true)).is_none());
}

fn wrap(body: &[u8], version: u32, compressed: bool) -> Vec<u8> {
    use std::io::Write;
    let bytes = if compressed {
        let mut writer = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
        writer.write_all(body).unwrap();
        writer.finish().unwrap()
    } else {
        body.to_vec()
    };
    let mut raw = Vec::new();
    let header = if version >= 22 { 73 } else { 41 };
    for field in [0x44be_c00c, header, body.len() as u32, bytes.len() as u32] {
        raw.extend(field.to_le_bytes());
    }
    raw.extend(Sha1::digest(body));
    raw.push(compressed as u8);
    raw.extend(version.to_le_bytes());
    raw.resize(header as usize, 0);
    raw.extend(bytes);
    raw
}

fn checked(bytes: Vec<u8>) -> DownloadManifest {
    let hash = format!("{:x}", Sha1::digest(&bytes));
    checked_manifest(
        bytes,
        "Game",
        &Element {
            app_name: "Game".into(),
            hash,
            ..Default::default()
        },
        "https://cdn.epicgames.com/pkg/title.manifest?ticket=only"
            .parse()
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn publisher_alias_requires_the_authenticated_artifact_digest_and_version() {
    let data = wrap(&body(18), 18, true);
    let url = Url::parse("https://cdn.epicgames.com/pkg/title.manifest").unwrap();
    let mut asset = Element {
        app_name: "GameLive".into(),
        hash: format!("{:x}", Sha1::digest(&data)),
        build_version: "v1.5".into(),
        ..Default::default()
    };
    let read = |asset: &Element| checked_manifest(data.clone(), "GameLive", asset, url.clone());
    assert_eq!(read(&asset).unwrap().app_name_string, "GameLive");
    let mut direct = asset.clone();
    direct.app_name = "Game".into();
    direct.build_version = "v1.6".into();
    assert!(checked_manifest(data.clone(), "Game", &direct, url.clone()).is_none());
    asset.build_version = "v1.6".into();
    assert!(read(&asset).is_none());
    asset.build_version.clear();
    assert!(read(&asset).is_none());
    asset.build_version = "v1.5".into();
    asset.app_name = "Other".into();
    assert!(read(&asset).is_none());
    asset.app_name = "GameLive".into();
    asset.hash = "0".repeat(40);
    assert!(read(&asset).is_none());
}

#[test]
fn update_uses_publisher_version_and_not_build_id() {
    for compressed in [true, false] {
        let m = checked(wrap(&body(18), 18, compressed));
        assert_eq!(m.build_version_string, "v1.5");
        assert_eq!(m.chunk_filesize_list[ID], 1234);
        assert_eq!(install_size(&m, &progress()), Ok(DATA.len() as u64));
        assert_eq!(
            link(&m, ID).unwrap().as_str(),
            format!("https://cdn.epicgames.com/pkg/ChunksV4/07/000000000000007B_{ID}.chunk")
        );
    }
}

#[test]
fn plain_v5_uses_extended_header_and_little_endian_url() {
    let m = checked(wrap(&body(22), 22, true));
    assert_eq!(m.chunk_filesize_list[ID], 1234);
    assert_eq!(
        link(&m, ID).unwrap().as_str(),
        "https://cdn.epicgames.com/pkg/ChunksV5/plain/07/ewAAAAAAAAA_AQAAAAIAAAADAAAABAAAAA.chunk"
    );
    let hash = m.chunk_sha_list.as_ref().unwrap()[ID].as_str();
    for compressed in [0, 1] {
        let mut chunk = encoded_chunk(DATA, compressed);
        chunk[4] = 4;
        chunk[8] = 98;
        chunk.splice(66..66, [0; 32]);
        assert_eq!(decode_chunk(&chunk, ID, Some(hash)).unwrap(), DATA);
        chunk[40] |= 2;
        assert!(decode_chunk(&chunk, ID, Some(hash)).is_none());
        chunk[40] = compressed;
        chunk[62] += 1;
        assert!(decode_chunk(&chunk, ID, Some(hash)).is_none());
    }
}

#[test]
fn game_import_and_install_agree_on_plain_v5_builds() {
    for (header, level) in [(23, 23), (24, 23), (24, 24)] {
        let payload = body(level);
        let raw = wrap(&payload, header, true);
        let hint = InstallHint::read(&raw).unwrap();
        assert!(hint.matches_executable("Game.exe"));
        let m = checked(raw);
        assert_eq!(m.manifest_file_version, u128::from(level));
        assert_eq!(install_size(&m, &progress()), Ok(DATA.len() as u64));
        assert_eq!(
            link(&m, ID).unwrap().as_str(),
            "https://cdn.epicgames.com/pkg/ChunksV5/plain/07/ewAAAAAAAAA_AQAAAAIAAAADAAAABAAAAA.chunk"
        );
        let mut protected = payload;
        let chunks = word(&protected, 0).unwrap() as usize;
        let end = chunks + word(&protected, chunks).unwrap() as usize;
        protected[end - 36] = 1;
        assert!(parse(&wrap(&protected, header, false)).is_none());
    }
    for (header, level) in [(25, 24), (24, 25)] {
        let raw = wrap(&body(level), header, false);
        assert!(InstallHint::read(&raw).is_none());
        assert!(parse(&raw).is_none());
    }
}

#[test]
fn bounded_sections_reject_protected_damaged_or_incomplete_packages() {
    let mut data = body(22);
    let packed = wrap(&data, 22, true);
    assert!(reader::payload(&packed, MAX_MANIFEST, 21).is_none());
    for at in [4, 8, 12, 16, 36] {
        let mut bad = packed.clone();
        bad[at] ^= 2;
        assert!(parse(&bad).is_none());
    }
    let chunks = word(&data, 0).unwrap() as usize;
    let end = chunks + word(&data, chunks).unwrap() as usize;
    data[end - 36] = 1;
    assert!(parse(&wrap(&data, 22, false)).is_none());
    data[end - 36] = 0;
    data[end + 5..end + 9].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(parse(&wrap(&data, 22, true)).is_none());
}

#[test]
fn game_packages_cannot_publish_into_egl_metadata() {
    let mut m = checked(wrap(&body(18), 18, false));
    for path in [
        ".egstore/client.manifest",
        r"Data\.EgStOrE\settings.json",
        "./.EGSTORE",
        r"EGSTOR~1\build.manifest",
    ] {
        m.file_manifest_list[0].filename = path.into();
        assert!(install_size(&m, &progress()).is_err(), "{path}");
    }
    m.file_manifest_list[0].filename = "Data/.egstore-preview.dat".into();
    assert_eq!(install_size(&m, &progress()), Ok(DATA.len() as u64));
}

#[test]
fn preflight_rejects_case_aliases_and_missing_chunk_mappings() {
    let mut m = checked(wrap(&body(18), 18, false));
    let mut duplicate = m.file_manifest_list[0].clone();
    duplicate.filename = "game.EXE".into();
    m.file_manifest_list.push(duplicate);
    assert!(install_size(&m, &progress()).is_err());
    m.file_manifest_list.pop();
    m.chunk_hash_list.clear();
    assert!(install_size(&m, &progress()).is_err());
}

#[test]
fn epic_unknown_tags_recover_installed_optional_groups_without_downloading_them_all() {
    use crate::{install::epic::selection::Mode, library::EpicInstall};
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let app = "ns:item:Fortnite";
    let raw = wrap(
        &tagged_files(
            &[
                &[],
                &["FortniteBRHighOptionalInstall"],
                &["FortniteBREpicOptionalInstall"],
                &["FortniteBROnDemand"],
                &["FortniteBRHighOptionalInstall", "FortniteBROnDemand"],
                &["required_by_publisher"],
            ],
            true,
        ),
        21,
        true,
    );
    let packages = |tags| {
        Packages::from_installation(
            app,
            dir,
            None,
            EpicInstall::Current {
                tags,
                exe: "Game.exe".into(),
                version: "original".into(),
            },
        )
        .unwrap()
    };
    let plan = |p: &Packages| {
        Mode::Existing(p)
            .read(&raw, "Fortnite", "build")
            .unwrap()
            .unwrap()
    };
    let unknown = packages(None);
    let explicit = packages(Some(Default::default()));
    assert_eq!(plan(&explicit).0.file_manifest_list.len(), 6);
    assert_eq!(plan(&unknown).0.file_manifest_list.len(), 2);
    // A stranded partial cannot opt the user into both quality tiers.
    std::fs::write(dir.join("File2"), &DATA[..1]).unwrap();
    assert_eq!(plan(&unknown).0.file_manifest_list.len(), 2);
    std::fs::write(dir.join("File4"), DATA).unwrap();
    assert_eq!(plan(&unknown).0.file_manifest_list.len(), 2);
    std::fs::write(dir.join("File3"), DATA).unwrap();
    let (m, selected, _) = plan(&unknown);
    assert_eq!(m.file_manifest_list.len(), 4);
    assert_eq!(selected.require_same_selection(&unknown), Ok(()));
    assert_eq!(selected.require_same_selection(&explicit), Err(CHANGED));
    let saved: Packages = serde_json::from_slice(&serde_json::to_vec(&selected).unwrap()).unwrap();
    assert!(saved.recover_dir.is_none() && saved.external.is_some());
    std::fs::write(dir.join("File2"), DATA).unwrap();
    assert_eq!(plan(&unknown).0.file_manifest_list.len(), 6);
    assert_eq!(plan(&saved).0.file_manifest_list.len(), 4);
}

#[test]
fn epic_edit_keeps_unselected_modes_and_languages_out_of_the_import() {
    use crate::install::epic::selection::{Mode, Snapshot};
    let app = "ns:item:Fortnite";
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let raw = wrap(
        &tagged_files(
            &[
                &[],
                &["FortniteBR"],
                &["Langru"],
                &["LangOther"],
                &["UninstalledMode"],
                &["FortniteBRHighOptionalInstall"],
                &["FortniteBREpicOptionalInstall"],
                &["FortniteBRHighOptionalInstall", "UninstalledMode"],
                &["FortniteBRHighOptionalInstall", "FortniteBR"],
            ],
            true,
        ),
        21,
        true,
    );
    let hash = format!("{:x}", Sha1::digest(&raw));
    let read = |mode: Mode<'_>| mode.read(&raw, "Fortnite", &hash).unwrap().unwrap();
    let old = Packages {
        requested: ["FortniteBR".to_string(), "Langru".to_string()].into(),
        external: Some("e".repeat(64)),
        ..Default::default()
    };
    let (installed, original, _) = read(Mode::Existing(&old));
    assert_eq!(installed.file_manifest_list.len(), 4);
    for f in &installed.file_manifest_list {
        std::fs::write(dir.join(&f.filename), DATA).unwrap();
    }
    let previous = Snapshot::fixture(dir, original.clone(), &installed);
    let mut c = read(Mode::Installed(app, dir, &previous)).2.unwrap();
    assert!(c.uses_epic_record());
    assert_eq!(c.bytes(), 4 * DATA.len() as u64);
    assert!(c.toggle(0));
    assert_eq!(c.required(), 2 * DATA.len() as u64);
    let serialized = serde_json::to_string(&c.choice().unwrap()).unwrap();
    assert!(!serialized.contains("Langru"));
    let choice = serde_json::from_str(&serialized).unwrap();
    let (updated, selected, _) = read(Mode::Imported(&choice, &original));
    assert_eq!(updated.file_manifest_list.len(), 6);
    assert_eq!(selected.external, original.external);
    let stored: Packages = serde_json::from_slice(&serde_json::to_vec(&selected).unwrap()).unwrap();
    let (repair, _, _) = read(Mode::Existing(&stored));
    assert_eq!(
        repair
            .file_manifest_list
            .iter()
            .map(|f| f.filename.as_str())
            .collect::<Vec<_>>(),
        ["Game.exe", "File1", "File2", "File5", "File7", "File8"]
    );
}
