use super::*;
use crate::install::tests::progress;
use std::future::ready;

async fn assemble<F: Future<Output = Result<Vec<u8>>> + Send + 'static>(
    file: &FileManifestList,
    manifest: &DownloadManifest,
    old: Option<fs::File>,
    out: &mut fs::File,
    progress: &Progress,
    fetch: impl FnMut(&FileChunkPart, Option<&str>) -> F,
) -> Result<()> {
    assemble_batch([(file, old, out)], manifest, progress, fetch).await
}

async fn assemble_batch<'a, F: Future<Output = Result<Vec<u8>>> + Send + 'static>(
    files: impl IntoIterator<Item = (&'a FileManifestList, Option<fs::File>, &'a mut fs::File)>,
    manifest: &'a DownloadManifest,
    progress: &Progress,
    fetch: impl FnMut(&FileChunkPart, Option<&str>) -> F,
) -> Result<()> {
    let mut plan = Plan::default();
    let mut outputs = Vec::new();
    for (index, (file, old, out)) in files.into_iter().enumerate() {
        plan.scan(index, file, manifest, old, out, progress)?;
        outputs.push(out);
    }
    fetch_missing(plan.needs, manifest, progress, fetch, |span, data| {
        span.write(outputs[span.target], data, progress)
    })
    .await
}

fn fixture(chunks: &[&str]) -> (FileManifestList, DownloadManifest) {
    let file = FileManifestList {
        file_chunk_parts: chunks
            .iter()
            .map(|text| FileChunkPart {
                guid: text.to_string(),
                size: text.len() as u128,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let manifest = DownloadManifest {
        chunk_sha_list: Some(
            chunks
                .iter()
                .map(|text| {
                    (
                        text.to_string(),
                        format!("{:X}", Sha1::digest(text.as_bytes())),
                    )
                })
                .collect(),
        ),
        ..Default::default()
    };
    (file, manifest)
}

fn run(task: impl Future<Output = Result<()>>) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(3), task)
                .await
                .expect("stalled Epic transfer")
        })
}

fn contents(out: &mut fs::File) -> Vec<u8> {
    let mut bytes = vec![];
    out.rewind().unwrap();
    out.read_to_end(&mut bytes).unwrap();
    bytes
}

#[test]
fn epic_preflight_checks_all_space_before_reuse_and_keeps_complete_partials() {
    let (_, mut manifest) = fixture(&["abc", "def", "ghi"]);
    for (name, chunks) in [
        ("installed", &["abc"][..]),
        ("complete", &["ghi"][..]),
        ("repair", &["abc", "def"][..]),
        ("new", &["ghi"][..]),
    ] {
        let (mut file, _) = fixture(chunks);
        file.filename = name.into();
        file.file_hash = format!("{:x}", Sha1::digest(chunks.concat().as_bytes()));
        manifest.file_manifest_list.push(file);
    }

    for outcome in [Err(DISK_ERROR), Err(STOP), Ok(())] {
        let dir = tempfile::tempdir().unwrap();
        let meter = progress();
        let job = Install::new(
            Target::Epic("studio:base:artifact".into()),
            dir.path().to_owned(),
            meter.clone(),
        )
        .unwrap();
        fs::write(job.dir.join("installed"), b"abc").unwrap();
        fs::write(job.dir.join("repair"), b"abcBAD").unwrap();
        fs::write(job.stage.join("complete"), b"ghi").unwrap();
        fs::write(job.stage.join("repair"), b"OLD").unwrap();
        let mut plan = Plan::default();
        let mut payload = transaction::Payload::default();
        let mut reserved = Vec::new();
        let stage = plan.prepare(&job, &manifest, &mut payload, |rel, bytes| {
            reserved.push((rel.to_owned(), bytes));
            if rel == Path::new("new") {
                if outcome == Err(STOP) {
                    meter.stop.store(true, Ordering::Release);
                } else {
                    return outcome;
                }
            }
            Ok(())
        });
        assert_eq!(
            reserved,
            [(PathBuf::from("repair"), 6), (PathBuf::from("new"), 3)]
        );
        assert_eq!(fs::read(job.dir.join("repair")).unwrap(), b"abcBAD");
        assert_eq!(fs::read(job.stage.join("complete")).unwrap(), b"ghi");
        if outcome.is_err() {
            assert_eq!(stage.err(), outcome.err());
            assert_eq!(fs::read(job.stage.join("repair")).unwrap(), b"OLD");
            assert!(!job.stage.join("new").exists());
            assert_eq!(meter.done.load(Ordering::Relaxed), 6);
            continue;
        }
        let stage = stage.unwrap();
        assert_eq!(meter.scanning.load(Ordering::Relaxed), 15);
        let mut requests = Vec::new();
        run(plan.transfer(&job, &manifest, |part, _| {
            requests.push(part.guid.clone());
            ready(Ok(part.guid.as_bytes().to_vec()))
        }))
        .unwrap();
        assert_eq!(requests, ["def"]);
        let paths = stage.finish(&job).unwrap();
        assert_eq!(paths, ["complete", "repair", "new"].map(PathBuf::from));
        assert_eq!(fs::read(job.stage.join("repair")).unwrap(), b"abcdef");
        assert_eq!(fs::read(job.stage.join("new")).unwrap(), b"ghi");
        assert_eq!(meter.done.load(Ordering::Relaxed), 15);
    }
}

#[test]
#[ignore = "requires DASH_EPIC_MANIFEST pointing to a local BuildPatch manifest"]
fn local_epic_manifest_download_budget() {
    let path = PathBuf::from(std::env::var_os("DASH_EPIC_MANIFEST").unwrap());
    let meta = path.symlink_metadata().unwrap();
    assert!(
        meta.is_file() && meta.file_attributes() & 0x400 == 0 && meta.len() <= MAX_MANIFEST as u64
    );
    let m = manifest::parse(&fs::read(path).unwrap()).expect("valid BuildPatch metadata");
    let p = progress();
    let installed = install_size(&m, &p).unwrap();
    assert_eq!(m.chunk_filesize_list.len(), m.chunk_hash_list.len());
    for id in m.chunk_hash_list.keys() {
        assert!(
            encoded_size(&m, id).is_some(),
            "invalid chunk size for {id}"
        );
    }

    // Count each referenced GUID directly in the manifest, independently of Plan.
    let ids: std::collections::HashSet<_> = m
        .file_manifest_list
        .iter()
        .flat_map(|f| f.file_chunk_parts.iter().map(|part| part.guid.as_str()))
        .collect();
    let total: u64 = ids
        .iter()
        .map(|&id| u64::try_from(m.chunk_filesize_list[id]).unwrap())
        .sum();
    let mut plan = Plan::default();
    // An empty anonymous file supplies only the stage length. No game files are opened.
    let mut empty = tempfile::tempfile().unwrap();
    for (index, file) in m.file_manifest_list.iter().enumerate() {
        plan.scan(index, file, &m, None, &mut empty, &p).unwrap();
    }
    assert_eq!(empty.metadata().unwrap().len(), 0);
    assert_eq!(plan.needs.len(), ids.len());
    assert!(ids.iter().all(|id| plan.indices.contains_key(id)));

    // Simulate every other GUID already available. Prefer a visibly compressed block.
    let sample = plan
        .needs
        .iter()
        .find(|n| m.chunk_filesize_list[&n.part.guid] < n.part.size)
        .unwrap_or(&plan.needs[0]);
    let one = Need {
        part: sample.part,
        hash: sample.hash,
        spans: sample.spans.clone(),
    };
    let guid = one.part.guid.as_str();
    let encoded = u64::try_from(m.chunk_filesize_list[guid]).unwrap();
    let decoded = one.spans.iter().map(|s| s.start + s.len).max().unwrap();
    assert!(encoded < total);
    let result = run(fetch_missing(
        plan.needs,
        &m,
        &p,
        |_, _| ready(Err("offline budget only")),
        |_, _| panic!("unexpected write"),
    ));
    assert_eq!(result, Err("offline budget only"));
    assert_eq!(p.payload(), Some((0, total)));
    assert_eq!(p.transferred(), 0);

    let patch = progress();
    run(fetch_missing(
        vec![one],
        &m,
        &patch,
        |part, _| {
            assert_eq!(part.guid, guid);
            assert_eq!(patch.payload(), Some((0, encoded)));
            ready(Ok(vec![0; decoded]))
        },
        |_, _| Ok(()),
    ))
    .unwrap();
    assert_eq!(patch.payload(), Some((encoded, encoded)));
    assert_eq!(patch.transferred(), 0);
    eprintln!(
        "Epic installed={installed} B, unique GUIDs={}, download={total} B, single GUID={guid}, patch download={encoded} B, decoded extent={decoded} B",
        ids.len()
    );
}

#[test]
fn global_epic_plan_reuses_later_files_and_charges_a_shared_guid_once() {
    let dir = tempfile::tempdir().unwrap();
    let p = progress();
    let job = Install::new(
        Target::Epic("studio:base:artifact".into()),
        dir.path().to_owned(),
        p.clone(),
    )
    .unwrap();
    let (_, mut manifest) = fixture(&["abc", "def", "ghi"]);
    manifest.chunk_filesize_list.insert("def".into(), 231);
    for i in 0..24 {
        let (mut file, _) = match i {
            0 => fixture(&["abc", "def", "ghi"]),
            22 => fixture(&["ghi", "def"]),
            23 => fixture(&["abc"]),
            _ => fixture(&["def"]),
        };
        file.filename = format!("file-{i}");
        manifest.file_manifest_list.push(file);
    }
    let mut plan = Plan::default();
    for (index, file) in manifest.file_manifest_list.iter().enumerate() {
        if index == 23 {
            fs::write(job.dir.join(&file.filename), b"abc").unwrap();
            plan.verified(index, file, false, &p).unwrap();
            p.verified(3);
            continue;
        }
        let mut out = fs::File::create_new(job.stage.join(&file.filename)).unwrap();
        if index == 22 {
            out.write_all(b"ghiBAD").unwrap();
        }
        plan.scan(index, file, &manifest, None, &mut out, &p)
            .unwrap();
    }
    assert_eq!(p.payload(), None);
    let mut calls = 0;
    run(plan.transfer(&job, &manifest, |part, _| {
        assert_eq!(part.guid, "def");
        assert_eq!(p.payload(), Some((0, 231)));
        assert_eq!(p.done.load(Ordering::Relaxed), 12);
        calls += 1;
        // The rejected attempt counts towards wire traffic only.
        p.received(400);
        ready(Ok(b"def".to_vec()))
    }))
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(p.payload(), Some((231, 231)));
    assert_eq!(p.transferred(), 400);
    assert_eq!(p.done.load(Ordering::Relaxed), 12 + 23 * 3);
    for i in 0..23 {
        let expected = match i {
            0 => b"abcdefghi".as_slice(),
            22 => b"ghidef",
            _ => b"def",
        };
        assert_eq!(
            fs::read(job.stage.join(format!("file-{i}"))).unwrap(),
            expected
        );
    }
    assert_eq!(fs::read(job.dir.join("file-23")).unwrap(), b"abc");
}

#[test]
fn epic_import_swapped_archives_recheck_observed_bytes_before_network_planning() {
    for corrupt in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let p = progress();
        let job = Install::new(
            Target::Epic("studio:base:artifact".into()),
            dir.path().to_owned(),
            p.clone(),
        )
        .unwrap();
        let (_, mut m) = fixture(&["aaa", "bbb", "ccc", "ddd"]);
        m.chunk_filesize_list.insert("bbb".into(), 179);
        for (name, old, target) in [
            ("one", b"aaabbb", ["aaa", "ddd"]),
            ("two", b"cccddd", ["ccc", "bbb"]),
        ] {
            fs::write(job.dir.join(name), old).unwrap();
            let (mut file, _) = fixture(&target);
            file.filename = name.into();
            m.file_manifest_list.push(file);
        }
        let mut plan = Plan::default();
        for (i, file) in m.file_manifest_list.iter().enumerate() {
            let mut out = fs::File::create_new(job.stage.join(&file.filename)).unwrap();
            plan.scan(
                i,
                file,
                &m,
                partial_file(&job.dir.join(&file.filename), false).unwrap(),
                &mut out,
                &p,
            )
            .unwrap();
        }
        if corrupt {
            fs::write(job.dir.join("one"), b"aaaBAD").unwrap();
        }
        run(plan.transfer(&job, &m, |part, _| {
            assert!(corrupt);
            assert_eq!(part.guid, "bbb");
            assert_eq!(p.payload(), Some((0, 179)));
            ready(Ok(b"bbb".to_vec()))
        }))
        .unwrap();
        let expected = if corrupt { 179 } else { 0 };
        assert_eq!(p.payload(), Some((expected, expected)));
        assert_eq!(p.done.load(Ordering::Relaxed), 12);
        assert_eq!(fs::read(job.stage.join("one")).unwrap(), b"aaaddd");
        assert_eq!(fs::read(job.stage.join("two")).unwrap(), b"cccbbb");
    }
}

#[test]
fn epic_import_egstore_moves_a_chunk_or_whole_sliced_file_only_with_current_digest() {
    const ID: &str = "00000001000000020000000300000004";
    for (sliced, damaged) in [(false, false), (true, false), (false, true), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let p = progress();
        let job = Install::new(
            Target::Epic("studio:base:artifact".into()),
            dir.path().to_owned(),
            p.clone(),
        )
        .unwrap();
        let store = job.dir.join(".egstore");
        fs::create_dir(&store).unwrap();
        let hash = format!("{:x}", Sha1::digest(b"abc"));
        let old = DownloadManifest {
            manifest_file_version: 21,
            app_name_string: "artifact".into(),
            build_version_string: "old".into(),
            launch_exe_string: "game.exe".into(),
            data_group_list: [(ID.to_owned(), 7)].into(),
            chunk_hash_list: [(ID.to_owned(), 123)].into(),
            chunk_sha_list: Some([(ID.to_owned(), hash.clone())].into()),
            chunk_filesize_list: [(ID.to_owned(), 3)].into(),
            file_manifest_list: vec![FileManifestList {
                filename: "old.pak".into(),
                file_hash: hash,
                file_chunk_parts: vec![FileChunkPart {
                    guid: ID.into(),
                    offset: 0,
                    size: 3,
                    link: None,
                }],
            }],
            custom_fields: Some(Default::default()),
            ..Default::default()
        };
        fs::write(store.join(format!("{ID}.manifest")), old.to_vec()).unwrap();
        let old_bytes = if damaged { b"BAD" } else { b"abc" };
        fs::write(job.dir.join("old.pak"), old_bytes).unwrap();
        let body = if sliced { "xabcy" } else { "abc" };
        let (mut file, mut m) = fixture(&[body]);
        m.app_name_string = "artifact".into();
        m.chunk_filesize_list.insert(body.into(), 147);
        file.filename = "new.pak".into();
        file.file_hash = format!(
            "{:x}",
            Sha1::digest(if sliced { b"abc".as_slice() } else { b"bc" })
        );
        file.file_chunk_parts[0].offset = 1;
        file.file_chunk_parts[0].size = if sliced { 3 } else { 2 };
        m.file_manifest_list.push(file);
        let mut plan = Plan::default();
        let mut out = fs::File::create_new(job.stage.join("new.pak")).unwrap();
        plan.scan(0, &m.file_manifest_list[0], &m, None, &mut out, &p)
            .unwrap();
        drop(out);
        run(plan.transfer(&job, &m, |part, _| {
            assert!(damaged);
            assert_eq!(part.guid, body);
            assert_eq!(p.payload(), Some((0, 147)));
            ready(Ok(body.as_bytes().to_vec()))
        }))
        .unwrap();
        let size = if damaged { 147 } else { 0 };
        assert_eq!(p.payload(), Some((size, size)));
        let expected = if sliced { b"abc".as_slice() } else { b"bc" };
        assert_eq!(fs::read(job.stage.join("new.pak")).unwrap(), expected);
        assert_eq!(fs::read(job.dir.join("old.pak")).unwrap(), old_bytes);
        assert_eq!(p.done.load(Ordering::Relaxed), expected.len() as u64);
    }
}

#[test]
fn import_combines_separate_patch_manifests_before_requesting_missing_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let p = progress();
    let job = Install::new(
        Target::Epic("studio:base:artifact".into()),
        dir.path().to_owned(),
        p.clone(),
    )
    .unwrap();
    let store = job.dir.join(".egstore");
    fs::create_dir(&store).unwrap();
    for (index, text) in ["abc", "def", "ghi"].into_iter().enumerate() {
        let id = format!("{:032x}", index + 1);
        let (mut file, mut old) = fixture(&[text]);
        let hash = format!("{:x}", Sha1::digest(text.as_bytes()));
        file.filename = format!("{index}.pak");
        file.file_hash = hash.clone();
        file.file_chunk_parts[0].guid = id.clone();
        let bytes = if text == "ghi" { "BAD" } else { text };
        fs::write(job.dir.join(&file.filename), bytes).unwrap();
        old.app_name_string = "artifact".into();
        old.manifest_file_version = 21;
        old.build_version_string = "old".into();
        old.data_group_list.insert(id.clone(), 7);
        old.chunk_hash_list.insert(id.clone(), 123);
        old.chunk_filesize_list.insert(id.clone(), 3);
        old.chunk_sha_list = Some([(id.clone(), hash)].into());
        old.file_manifest_list.push(file);
        old.custom_fields = Some(Default::default());
        fs::write(store.join(format!("{id}.manifest")), old.to_vec()).unwrap();
    }

    let (mut file, mut m) = fixture(&["abc", "def", "ghi"]);
    file.filename = "combined.pak".into();
    file.file_hash = format!("{:x}", Sha1::digest(b"abcdefghi"));
    m.app_name_string = "artifact".into();
    m.chunk_filesize_list.insert("ghi".into(), 147);
    m.file_manifest_list.push(file);
    let mut plan = Plan::default();
    let mut out = fs::File::create_new(job.stage.join("combined.pak")).unwrap();
    plan.scan(0, &m.file_manifest_list[0], &m, None, &mut out, &p)
        .unwrap();
    drop(out);
    run(plan.transfer(&job, &m, |part, _| {
        assert_eq!(part.guid, "ghi");
        assert_eq!(p.payload(), Some((0, 147)));
        ready(Ok(b"ghi".to_vec()))
    }))
    .unwrap();
    assert_eq!(p.payload(), Some((147, 147)));
    assert_eq!(p.done.load(Ordering::Relaxed), 9);
    assert_eq!(
        fs::read(job.stage.join("combined.pak")).unwrap(),
        b"abcdefghi"
    );
    assert_eq!(fs::read(job.dir.join("2.pak")).unwrap(), b"BAD");
}

#[test]
fn repeated_import_manifests_do_not_reread_a_damaged_archive_or_its_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let p = progress();
    let job = Install::new(
        Target::Epic("studio:base:artifact".into()),
        dir.path().to_owned(),
        p.clone(),
    )
    .unwrap();
    let store = job.dir.join(".egstore");
    fs::create_dir(&store).unwrap();
    fs::write(job.dir.join("bad.pak"), b"BADBAD").unwrap();
    let (mut file, mut m) = fixture(&["abc", "abc"]);
    file.filename = "bad.pak".into();
    file.file_hash = format!("{:x}", Sha1::digest(b"abcabc"));
    m.app_name_string = "artifact".into();
    m.chunk_filesize_list.insert("abc".into(), 147);
    m.file_manifest_list.push(file);

    let mut old = m.clone();
    let id = "00000001000000020000000300000004";
    old.manifest_file_version = 21;
    old.custom_fields = Some(Default::default());
    old.data_group_list.insert(id.into(), 7);
    old.chunk_hash_list.insert(id.into(), 123);
    old.chunk_filesize_list = [(id.into(), 3)].into();
    old.chunk_sha_list = Some([(id.into(), format!("{:x}", Sha1::digest(b"abc")))].into());
    for part in &mut old.file_manifest_list[0].file_chunk_parts {
        part.guid = id.into();
    }
    let mut metadata_bytes = 0u64;
    for (index, name) in ["bad.pak", "./bad.pak", "BAD.PAK"].into_iter().enumerate() {
        old.build_version_string = format!("v{index}");
        old.file_manifest_list[0].filename = name.into();
        let bytes = old.to_vec();
        metadata_bytes += bytes.len() as u64;
        fs::write(store.join(format!("{index}.manifest")), bytes).unwrap();
    }

    let mut plan = Plan::default();
    let mut payload = transaction::Payload::default();
    let stage = plan.prepare(&job, &m, &mut payload, |_, _| Ok(())).unwrap();
    let scanned = p.processed.load(Ordering::Relaxed);
    assert_eq!(scanned, 6 + 6);
    run(plan.transfer(&job, &m, |part, _| {
        assert_eq!(part.guid, "abc");
        let read = p.processed.load(Ordering::Relaxed) - scanned - metadata_bytes;
        // One whole-file candidate and two different offsets, once each.
        assert_eq!(read, 6 + 3 + 3);
        assert_eq!(p.payload(), Some((0, 147)));
        ready(Ok(b"abc".to_vec()))
    }))
    .unwrap();
    stage.finish(&job).unwrap();
    assert_eq!(p.payload(), Some((147, 147)));
    assert_eq!(fs::read(job.stage.join("bad.pak")).unwrap(), b"abcabc");
    assert_eq!(fs::read(job.dir.join("bad.pak")).unwrap(), b"BADBAD");
}

#[test]
fn malformed_response_never_credits_the_guid_or_writes_a_short_slice() {
    let (mut file, mut manifest) = fixture(&["abc", "def", "abc"]);
    file.file_chunk_parts[0].size = 1;
    file.file_chunk_parts[2].offset = 1;
    file.file_chunk_parts[2].size = 2;
    manifest.chunk_filesize_list.insert("abc".into(), 231);
    let p = progress();
    let mut out = tempfile::tempfile().unwrap();
    out.write_all(b"XdefYY").unwrap();
    let result = run(assemble(&file, &manifest, None, &mut out, &p, |_, _| {
        ready(Ok(b"a".to_vec()))
    }));
    assert_eq!(result, Err(PATH_ERROR));
    assert_eq!(p.payload(), Some((0, 231)));
    assert_eq!(contents(&mut out), b"XdefYY");
}

#[test]
fn invalid_encoded_sizes_never_stand_in_for_missing_network_bytes() {
    let (file, mut manifest) = fixture(&["abc"]);
    for size in [0, 41, MAX_CHUNK_BODY as u128 + 1, u128::MAX] {
        manifest.chunk_filesize_list.insert("abc".into(), size);
        let mut out = tempfile::tempfile().unwrap();
        let p = progress();
        run(assemble(&file, &manifest, None, &mut out, &p, |_, _| {
            ready(Ok(b"abc".to_vec()))
        }))
        .unwrap();
        assert_eq!(p.payload(), None);
        assert_eq!(contents(&mut out), b"abc");
    }
}

#[test]
fn small_files_share_the_window_and_one_download_for_slices_of_a_chunk() {
    let (a, manifest) = fixture(&["abc", "def", "ghi"]);
    let (mut first, _) = fixture(&["abc"]);
    let (second, _) = fixture(&["def"]);
    let (mut third, _) = fixture(&["abc", "ghi"]);
    first.file_chunk_parts[0].size = 1;
    third.file_chunk_parts[0].offset = 1;
    third.file_chunk_parts[0].size = 2;
    let mut one = tempfile::tempfile().unwrap();
    let mut two = tempfile::tempfile().unwrap();
    let mut three = tempfile::tempfile().unwrap();
    three.write_all(b"XXghi").unwrap();
    let meter = progress();
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut calls = Vec::new();
    run(assemble_batch(
        [
            (&first, None, &mut one),
            (&second, None, &mut two),
            (&third, None, &mut three),
        ],
        &manifest,
        &meter,
        |part, _| {
            calls.push(part.guid.clone());
            let key = part.guid.clone();
            let gate = gate.clone();
            let meter = meter.clone();
            async move {
                if key == "abc" {
                    gate.notified().await;
                } else if key == "def" {
                    gate.notify_one();
                }
                let mut data = vec![];
                append_body(&mut data, key.as_bytes(), &meter).await?;
                Ok(data)
            }
        },
    ))
    .unwrap();
    assert_eq!(calls, ["abc", "def"]);
    assert_eq!(contents(&mut one), b"a");
    assert_eq!(contents(&mut two), b"def");
    assert_eq!(contents(&mut three), b"bcghi");
    assert_eq!(meter.done.load(Ordering::Relaxed) as u128, a.size());
    assert_eq!(meter.transferred(), 6);
}

#[test]
fn adjacent_parts_prove_complete_chunks_on_resume_and_update() {
    let (mut file, manifest) = fixture(&["abc", "abc", "def", "def"]);
    for pair in file.file_chunk_parts.chunks_exact_mut(2) {
        pair[0].size = 1;
        pair[1].offset = 1;
        pair[1].size = 2;
    }
    let mut out = tempfile::tempfile().unwrap();
    out.write_all(b"abcBAD").unwrap();
    let mut old = tempfile::tempfile().unwrap();
    old.write_all(b"BADdef").unwrap();
    let meter = progress();
    run(assemble(
        &file,
        &manifest,
        Some(old),
        &mut out,
        &meter,
        |_, _| ready(Err("unexpected request")),
    ))
    .unwrap();
    assert_eq!(contents(&mut out), b"abcdef");
    assert_eq!(meter.done.load(Ordering::Relaxed), 6);
    // Both files were read in full, including the two bad ranges. Only
    // the replacement for "def" was written. Reusing "abc" is not a write.
    assert_eq!(meter.processed.load(Ordering::Relaxed), 6 + 6 + 3);
    assert_eq!(meter.transferred(), 0);
    assert_eq!(meter.payload(), Some((0, 0)));
}

#[test]
fn rejected_archive_reads_show_disk_activity_before_the_first_request() {
    let (file, manifest) = fixture(&["abc"]);
    let mut out = tempfile::tempfile().unwrap();
    out.write_all(b"BAD").unwrap();
    let mut old = tempfile::tempfile().unwrap();
    old.write_all(b"OLD").unwrap();
    let meter = progress();
    run(assemble(
        &file,
        &manifest,
        Some(old),
        &mut out,
        &meter,
        |part, _| {
            assert_eq!(meter.processed.load(Ordering::Relaxed), 3 + 3);
            assert_eq!(meter.done.load(Ordering::Relaxed), 0);
            assert_eq!(meter.transferred(), 0);
            ready(Ok(part.guid.as_bytes().to_vec()))
        },
    ))
    .unwrap();
    assert_eq!(contents(&mut out), b"abc");
    assert_eq!(meter.processed.load(Ordering::Relaxed), 3 + 3 + 3);
    assert_eq!(meter.done.load(Ordering::Relaxed), 3);
}

#[test]
fn short_or_paused_candidate_reads_only_credit_bytes_actually_read() {
    let meter = progress();
    let mut buf = [0; 6];
    assert!(!read_candidate(&mut &b"abc"[..], &mut buf, &meter).unwrap());
    assert_eq!(meter.processed.load(Ordering::Relaxed), 3);

    struct PauseAfterRead<'a>(&'a Progress);
    impl Read for PauseAfterRead<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            assert!(!self.0.stop.swap(true, Ordering::Release));
            buf[0] = 1;
            Ok(1)
        }
    }
    assert_eq!(
        read_candidate(&mut PauseAfterRead(&meter), &mut buf, &meter),
        Err(STOP)
    );
    assert_eq!(meter.processed.load(Ordering::Relaxed), 4);
    assert_eq!(meter.done.load(Ordering::Relaxed), 0);
    assert_eq!(meter.transferred(), 0);
}

#[test]
fn installed_swaps_and_saved_chunks_need_no_download_or_old_file_writes() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let root = tempfile::tempdir().unwrap();
    let old = root.path().join("archive");
    let stage = root.path().join("stage");
    fs::write(&old, b"aaabbbOLDccc").unwrap();
    fs::write(&stage, b"BADBADdddBAD").unwrap();
    let _guard = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&old)
        .unwrap();
    let mut out = partial_file(&stage, true).unwrap().unwrap();
    let (file, manifest) = fixture(&["bbb", "aaa", "ddd", "ccc"]);
    let meter = progress();
    run(assemble(
        &file,
        &manifest,
        partial_file(&old, false).unwrap(),
        &mut out,
        &meter,
        |_, _| ready(Err("unexpected request")),
    ))
    .unwrap();
    let expected = format!("{:x}", Sha1::digest(b"bbbaaadddccc"));
    assert!(valid_file(&stage, 12, &expected, &meter).unwrap());
    assert_eq!(fs::read(old).unwrap(), b"aaabbbOLDccc");
    assert_eq!(meter.done.load(Ordering::Relaxed), 12);
    assert_eq!(meter.network.load(Ordering::Relaxed), 0);
}

#[test]
fn multi_megabyte_patch_uses_both_local_copies_and_one_compressed_response() {
    const MIB: usize = 1024 * 1024;
    let guid = "00000001000000020000000300000004";
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("live.bin");
    let stage = dir.path().join("staging.bin");
    let (a, b, c) = (vec![b'a'; MIB], vec![b'b'; MIB], vec![b'c'; MIB]);
    fs::write(&old, &a).unwrap();
    let mut partial = vec![0; 2 * MIB];
    partial.extend(&c);
    fs::write(&stage, partial).unwrap();
    let mut out = partial_file(&stage, true).unwrap().unwrap();
    let (mut file, mut manifest) = fixture(&["old", guid, "saved", guid]);
    for part in &mut file.file_chunk_parts {
        part.size = MIB as u128;
    }
    for (name, data) in [("old", &a), (guid, &b), ("saved", &c)] {
        manifest
            .chunk_sha_list
            .as_mut()
            .unwrap()
            .insert(name.into(), format!("{:X}", Sha1::digest(data)));
    }
    let encoded = crate::install::epic::tests::encoded_chunk(&b, 1);
    manifest
        .chunk_filesize_list
        .insert(guid.into(), encoded.len() as u128);
    let meter = progress();
    let mut calls = 0;
    run(assemble(
        &file,
        &manifest,
        partial_file(&old, false).unwrap(),
        &mut out,
        &meter,
        |part, hash| {
            assert_eq!(part.guid, guid);
            assert_eq!(meter.payload(), Some((0, encoded.len() as u64)));
            calls += 1;
            let expected = hash.unwrap().to_string();
            let data = encoded.clone();
            let p = meter.clone();
            async move {
                let mut response = Vec::new();
                for piece in data.chunks(257) {
                    assert!(append_body(&mut response, piece, &p).await?);
                }
                decode_chunk(&response, guid, Some(&expected)).ok_or("decode")
            }
        },
    ))
    .unwrap();
    drop(out);
    let mut hash = Sha1::new();
    for piece in [&a, &b, &c, &b] {
        hash.update(piece);
    }
    let expected = format!("{:x}", hash.finalize());
    let size = (4 * MIB) as u64;
    assert!(valid_file(&stage, size, &expected, &meter).unwrap());
    assert_eq!(calls, 1);
    assert_eq!(meter.done.load(Ordering::Relaxed), size);
    assert_eq!(meter.transferred(), encoded.len() as u64);
    assert_eq!(
        meter.payload(),
        Some((encoded.len() as u64, encoded.len() as u64))
    );
    assert!(meter.transferred() < MIB as u64);
    assert_eq!(fs::read(old).unwrap(), a);
}

#[test]
fn damaged_ranges_missing_or_zero_digests_and_unproven_slices_are_fetched() {
    let (mut file, mut manifest) = fixture(&["aaa", "bbb", "ccc", "ddd", "xzz"]);
    let hashes = manifest.chunk_sha_list.as_mut().unwrap();
    hashes.remove("bbb");
    hashes.insert("ccc".into(), "0".repeat(40));
    file.file_chunk_parts[4].offset = 1;
    file.file_chunk_parts[4].size = 2;
    let mut out = tempfile::tempfile().unwrap();
    out.write_all(b"aaabbbcccBADzz").unwrap();
    let mut old = tempfile::tempfile().unwrap();
    old.write_all(b"OLDbbbcccBADzz").unwrap();
    let meter = progress();
    let mut requested = Vec::new();
    run(assemble(
        &file,
        &manifest,
        Some(old),
        &mut out,
        &meter,
        |part, _| {
            requested.push(part.guid.clone());
            let meter = meter.clone();
            let bytes = part.guid.as_bytes().to_vec();
            async move {
                let mut data = Vec::new();
                append_body(&mut data, &bytes, &meter).await?;
                Ok(data)
            }
        },
    ))
    .unwrap();
    assert_eq!(requested, ["bbb", "ccc", "ddd", "xzz"]);
    assert_eq!(contents(&mut out), b"aaabbbcccdddzz");
    assert_eq!(meter.done.load(Ordering::Relaxed), 14);
    assert_eq!(meter.transferred(), 12);
    assert_eq!(meter.payload(), None);
}

#[test]
fn bounded_pipeline_refills_before_first_finishes_and_deduplicates_slices() {
    use std::sync::atomic::AtomicUsize;
    let (mut file, manifest) = fixture(&["abc", "d", "e", "f", "g", "h", "abc"]);
    file.file_chunk_parts[6].offset = 1;
    file.file_chunk_parts[6].size = 1;
    let (other_file, _) = fixture(&["abc"]);
    let mut other = tempfile::tempfile().unwrap();
    let meter = progress();
    let mut out = tempfile::tempfile().unwrap();
    let active = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut peak = 0;
    let mut calls = Vec::new();
    run(assemble_batch(
        [(&file, None, &mut out), (&other_file, None, &mut other)],
        &manifest,
        &meter,
        |part, _| {
            let gate = gate.clone();
            let active = active.clone();
            peak = peak.max(active.fetch_add(1, Ordering::Relaxed) + 1);
            calls.push(part.guid.clone());
            let key = part.guid.clone();
            async move {
                // Request #1 cannot finish until request #5 starts.
                match key.as_str() {
                    "abc" => gate.notified().await,
                    "g" => gate.notify_one(),
                    _ => {}
                }
                active.fetch_sub(1, Ordering::Relaxed);
                Ok(key.into_bytes())
            }
        },
    ))
    .unwrap();
    assert_eq!(peak, STREAMS);
    assert_eq!(calls, ["abc", "d", "e", "f", "g", "h"]);
    assert_eq!(contents(&mut out), b"abcdefghb");
    assert_eq!(meter.done.load(Ordering::Relaxed), 12);
    assert_eq!(contents(&mut other), b"abc");
}

#[test]
fn retry_preserves_an_out_of_order_success_and_only_fetches_gaps() {
    let (file, mut manifest) = fixture(&["aaa", "bbb", "ccc", "ddd", "eee"]);
    for part in &file.file_chunk_parts {
        manifest.chunk_filesize_list.insert(part.guid.clone(), 150);
    }
    let mut out = tempfile::tempfile().unwrap();
    let meter = progress();
    let gate = Arc::new(tokio::sync::Notify::new());
    let result = run(assemble(
        &file,
        &manifest,
        None,
        &mut out,
        &meter,
        |part, _| {
            let gate = gate.clone();
            let key = part.guid.clone();
            async move {
                match key.as_str() {
                    "aaa" => {
                        gate.notified().await;
                        Err("interrupted")
                    }
                    "bbb" => Ok(b"bbb".to_vec()),
                    _ => {
                        // The fifth request starts only after the stage contains bbb.
                        if key == "eee" {
                            gate.notify_one();
                        }
                        std::future::pending().await
                    }
                }
            }
        },
    ));
    assert_eq!(result, Err("interrupted"));
    assert_eq!(meter.payload(), Some((150, 750)));
    assert_eq!(meter.done.load(Ordering::Relaxed), 3);
    assert_eq!(&contents(&mut out)[3..], b"bbb");
    let mut requested = Vec::new();
    let meter = progress();
    run(assemble(
        &file,
        &manifest,
        None,
        &mut out,
        &meter,
        |part, _| {
            requested.push(part.guid.clone());
            ready(Ok(part.guid.as_bytes().to_vec()))
        },
    ))
    .unwrap();
    assert_eq!(requested, ["aaa", "ccc", "ddd", "eee"]);
    assert_eq!(meter.payload(), Some((600, 600)));
    assert_eq!(contents(&mut out), b"aaabbbcccdddeee");
    assert_eq!(meter.done.load(Ordering::Relaxed), 15);
}

#[test]
fn stop_after_fetch_prevents_stage_writes_and_bad_ranges_do_not_dispatch() {
    let (mut file, mut manifest) = fixture(&["abc"]);
    manifest.chunk_filesize_list.insert("abc".into(), 300);
    let meter = progress();
    let mut out = tempfile::tempfile().unwrap();
    out.write_all(b"old").unwrap();
    let result = run(assemble(
        &file,
        &manifest,
        None,
        &mut out,
        &meter,
        |_, _| {
            let meter = meter.clone();
            async move {
                meter.stop.store(true, Ordering::Release);
                Ok(b"abc".to_vec())
            }
        },
    ));
    assert_eq!(result, Err(STOP));
    assert_eq!(meter.payload(), Some((0, 300)));
    assert_eq!(contents(&mut out), b"old");
    assert_eq!(meter.done.load(Ordering::Relaxed), 0);
    meter.stop.store(false, Ordering::Release);
    file.file_chunk_parts[0].offset = MAX_CHUNK as u128;
    let result = run(assemble(
        &file,
        &manifest,
        None,
        &mut out,
        &meter,
        |_, _| ready(Err("unexpected request")),
    ));
    assert_eq!(result, Err(PATH_ERROR));
    assert_eq!(contents(&mut out), b"old");
}
