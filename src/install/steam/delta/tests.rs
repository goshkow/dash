use super::*;
use crate::install::tests::progress;

fn parts<'a>(chunks: &[(&'a [u8], u32)]) -> Vec<Part<&'a [u8]>> {
    let mut offset = 0;
    chunks
        .iter()
        .map(|&(bytes, compressed)| {
            let part = Part {
                id: (bytes.len() as u32, Sha1::digest(bytes).into()),
                offset,
                compressed,
                fetch: bytes,
            };
            offset += bytes.len() as u64;
            part
        })
        .collect()
}

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn old<'a>(path: &'a Path, lengths: Option<&'a [u32]>) -> Option<Prior<'a>> {
    partial_file(path, false).unwrap().map(|file| Prior {
        file,
        root: path.parent().unwrap(),
        rel: Path::new(path.file_name().unwrap()),
        destination_lengths: lengths,
    })
}

#[test]
fn steam_delta_already_updated_outside_dash_keeps_the_live_file_without_staging() {
    let game = tempfile::tempdir().unwrap();
    let rel = Path::new("archive");
    let file = game.path().join(rel);
    let block = vec![3; 1 << 20];
    let expected = block.repeat(8);
    let hash = format!("{:x}", Sha1::digest(&expected));
    let size = expected.len() as u64;
    let previous = (size, "a".repeat(40));
    let parts = parts(&[(block.as_slice(), 1234); 8]);
    fs::write(&file, &expected).unwrap();
    let p = progress();
    let mut payload = transaction::Payload::default();
    assert!(reuse_current(
        game.path(),
        rel,
        (size, &hash),
        Some(&previous),
        &parts,
        &mut payload,
        &p
    )
    .unwrap());
    assert_eq!(payload.lock_reused(game.path(), &p).unwrap().len(), 1);
    assert_eq!(payload.inventory.get(rel), Some(&(size, hash.clone())));
    assert_eq!(p.scanning.load(Ordering::Relaxed), size);
    assert_eq!(p.done.load(Ordering::Relaxed), 0);
    drop(payload);

    // The last case misses all three probes, so only a full hash can reject it.
    for (index, reads) in [(0, 1), (7, 2), (4, 3), (2, 11)] {
        let mut damaged = expected.clone();
        damaged[index * block.len()] ^= 1;
        fs::write(&file, &damaged).unwrap();
        let p = progress();
        let mut payload = transaction::Payload::default();
        assert!(!reuse_current(
            game.path(),
            rel,
            (size, &hash),
            Some(&previous),
            &parts,
            &mut payload,
            &p
        )
        .unwrap());
        assert_eq!(
            p.processed.load(Ordering::Relaxed),
            reads * block.len() as u64
        );
        assert_eq!(p.done.load(Ordering::Relaxed), 0);
        assert_eq!(p.transferred(), 0);
        assert_eq!(p.payload(), None);
    }
}

#[test]
fn steam_delta_rejected_partial_and_bad_old_file_advance_only_the_block_pass() {
    let game = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let p = progress();
    let mut batch = Batch::default();
    let mut payload = transaction::Payload::default();
    let hash = format!("{:x}", Sha1::digest(b"AAAABBBB"));
    for rel in ["first", "second"].map(Path::new) {
        fs::write(game.path().join(rel), b"XXXXYYYY").unwrap();
        fs::write(stage.path().join(rel), [0; 8]).unwrap();
        assert!(!payload
            .examine(rel, &game.path().join(rel), 8, &hash, &p)
            .unwrap());
    }
    assert_eq!(p.scanning.load(Ordering::Relaxed), 16);
    batch.begin_matching(16, &p);
    for (name, checked) in [("first", 8), ("second", 16)] {
        let rel = Path::new(name);
        plan_file(
            stage.path(),
            rel,
            old(&game.path().join(rel), None),
            8,
            parts(&[(b"AAAA", 1), (b"BBBB", 3)]),
            &p,
            &mut batch,
        )
        .unwrap();
        assert_eq!(
            *p.local_check.lock().unwrap(),
            Some((LocalCheck::Blocks, checked, 16))
        );
        assert_eq!(p.done.load(Ordering::Relaxed), 0);
        assert_eq!((p.transferred(), p.payload()), (0, None));
    }
    run(transfer(stage.path(), batch, &p, |block| {
        std::future::ready(Ok(block.to_vec()))
    }))
    .unwrap();
    assert!(p.local_check.lock().unwrap().is_none());
    assert_eq!(p.payload(), Some((4, 4)));
    assert_eq!(p.done.load(Ordering::Relaxed), 16);
}

#[test]
fn steam_delta_repeated_writes_show_local_bytes_then_restore_the_scan() {
    for (pass, saved, total) in [
        (LocalCheck::Saved, Some(4), 4092),
        (LocalCheck::Blocks, None, 4096),
    ] {
        let p = progress();
        let scan = Some((pass, 27, 90));
        p.check_position(pass, 27, 90);
        p.processed.store(4, Ordering::Relaxed); // source read
        let clock = std::cell::Cell::new(Instant::now());
        let mut copied = 0;
        copy_repeated(
            &p,
            (0..4096).step_by(4).collect(),
            saved,
            4,
            || clock.get(),
            |offset| {
                assert_ne!(Some(offset), saved);
                let expected = if copied == 0 {
                    scan
                } else {
                    Some((LocalCheck::Reuse, copied, total))
                };
                assert_eq!(*p.local_check.lock().unwrap(), expected);
                clock.set(clock.get() + Duration::from_secs(2));
                copied += 4;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(copied, total);
        assert_eq!(*p.local_check.lock().unwrap(), scan);
        assert_eq!(p.done.load(Ordering::Relaxed), 4096);
        assert_eq!(p.processed.load(Ordering::Relaxed), 4096);
        assert_eq!((p.transferred(), p.payload()), (0, None));
    }
}

#[test]
fn steam_delta_repeated_fast_writes_stay_on_scan_and_failure_restores_it() {
    for slow in [false, true] {
        let p = progress();
        let scan = Some((LocalCheck::Blocks, 5, 17));
        p.check_position(LocalCheck::Blocks, 5, 17);
        let clock = std::cell::Cell::new(Instant::now());
        let result = copy_repeated(
            &p,
            vec![0, 4, 8],
            None,
            4,
            || clock.get(),
            |offset| {
                let cursor = *p.local_check.lock().unwrap();
                if slow && offset == 4 {
                    assert_eq!(cursor, Some((LocalCheck::Reuse, 4, 12)));
                    return Err(DISK_ERROR);
                }
                assert_eq!(cursor, scan);
                if slow {
                    clock.set(clock.get() + Duration::from_secs(2));
                }
                Ok(())
            },
        );
        assert_eq!(result, if slow { Err(DISK_ERROR) } else { Ok(()) });
        assert_eq!(p.done.load(Ordering::Relaxed), if slow { 4 } else { 12 });
        assert_eq!(*p.local_check.lock().unwrap(), scan);
        assert_eq!((p.transferred(), p.payload()), (0, None));
    }
}

#[test]
fn steam_delta_same_size_old_layout_cannot_hide_a_new_matching_range() {
    let game = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let rel = Path::new("archive");
    let file = game.path().join(rel);
    fs::write(&file, b"AAAABBBBXXXX").unwrap();
    let p = progress();
    let mut batch = Batch::default();
    plan_file(
        stage.path(),
        rel,
        old(&file, Some(&[4, 2, 2, 4])),
        12,
        parts(&[(b"AAAA", 1), (b"BBBB", 3), (b"CCCC", 2)]),
        &p,
        &mut batch,
    )
    .unwrap();
    assert_eq!(p.done.load(Ordering::Relaxed), 8);
    assert_eq!(
        *p.local_check.lock().unwrap(),
        Some((LocalCheck::Blocks, 12, 12))
    );
    assert_eq!(p.payload(), None);
    assert_eq!(p.transferred(), 0);
    // The old first and last ranges were not probed a second time.
    assert!(p.processed.load(Ordering::Relaxed) <= 16);
    run(transfer(stage.path(), batch, &p, |block| {
        assert_eq!(block, b"CCCC");
        std::future::ready(Ok(block.to_vec()))
    }))
    .unwrap();
    assert_eq!(p.payload(), Some((2, 2)));
    assert!(p.local_check.lock().unwrap().is_none());
    assert_eq!(p.done.load(Ordering::Relaxed), 12);
    assert_eq!(fs::read(stage.path().join(rel)).unwrap(), b"AAAABBBBCCCC");
}

#[test]
fn steam_delta_two_archives_exchange_blocks_without_a_request() {
    let game = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let p = progress();
    let mut batch = Batch::default();
    for (name, head, before, after) in [
        ("a", b"aaaa", b"bbbb", b"dddd"),
        ("b", b"cccc", b"dddd", b"bbbb"),
    ] {
        let rel = Path::new(name);
        let file = game.path().join(rel);
        fs::write(&file, [head.as_slice(), before].concat()).unwrap();
        plan_file(
            stage.path(),
            rel,
            old(&file, None),
            8,
            parts(&[(head, 3), (after, 4)]),
            &p,
            &mut batch,
        )
        .unwrap();
    }
    run(transfer(stage.path(), batch, &p, |_| {
        std::future::ready(Err(CONTENT))
    }))
    .unwrap();
    assert_eq!(p.payload(), Some((0, 0)));
    assert_eq!(p.done.load(Ordering::Relaxed), 16);
    assert_eq!(fs::read(stage.path().join("a")).unwrap(), b"aaaadddd");
    assert_eq!(fs::read(stage.path().join("b")).unwrap(), b"ccccbbbb");
    assert_eq!(fs::read(game.path().join("a")).unwrap(), b"aaaabbbb");
    assert_eq!(fs::read(game.path().join("b")).unwrap(), b"ccccdddd");
}

#[test]
fn steam_delta_prioritizes_an_indexed_content_match_when_both_paths_exist() {
    let game = tempfile::tempdir().unwrap();
    let a = Path::new("a");
    let b = Path::new("b");
    fs::write(game.path().join(a), b"AAAA").unwrap();
    fs::write(game.path().join(b), b"BBBB").unwrap();
    for (rel, other) in [(a, b), (b, a)] {
        let source = prior(game.path(), rel, Some(other), Some(&[2, 2]))
            .unwrap()
            .unwrap();
        assert_eq!(source.rel, other);
        assert_eq!(source.destination_lengths, Some([2, 2].as_slice()));
    }
    let fallback = prior(game.path(), a, Some(Path::new("../other")), None)
        .unwrap()
        .unwrap();
    assert_eq!(fallback.rel, a);
}

#[test]
fn steam_delta_stale_rename_preserves_destination_layout_for_the_fallback() {
    let game = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let rel = Path::new("data");
    let other = Path::new("old");
    fs::write(game.path().join(other), b"xxxxx").unwrap();
    fs::write(game.path().join(rel), b"abCDE").unwrap();
    let p = progress();
    let mut batch = Batch::default();
    let source = prior(game.path(), rel, Some(other), Some(&[2, 3])).unwrap();
    plan_file(
        stage.path(),
        rel,
        source,
        5,
        parts(&[(b"CDE", 3), (b"ab", 2)]),
        &p,
        &mut batch,
    )
    .unwrap();
    // Neither candidate should be scanned with the other file's layout.
    assert_eq!(p.processed.load(Ordering::Relaxed), 10);
    run(transfer(stage.path(), batch, &p, |_| {
        std::future::ready(Err(CONTENT))
    }))
    .unwrap();
    assert_eq!(p.payload(), Some((0, 0)));
    assert_eq!(fs::read(stage.path().join(rel)).unwrap(), b"CDEab");
}

#[test]
fn steam_delta_shifted_probes_read_each_distinct_range_once() {
    let game = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let rel = Path::new("archive");
    let file = game.path().join(rel);
    for data in [b"AAAABBBB".as_slice(), b"AAAABBBBCCCCDDDD"] {
        fs::write(&file, data).unwrap();
        let p = progress();
        let mut batch = Batch::default();
        plan_file(
            stage.path(),
            rel,
            old(&file, None),
            12,
            parts(&[(b"xxxx", 1), (b"yyyy", 2), (b"zzzz", 3)]),
            &p,
            &mut batch,
        )
        .unwrap();
        assert_eq!(p.processed.load(Ordering::Relaxed), data.len() as u64);
        assert_eq!(batch.pending.len(), 3);
    }

    // The same offset with a different width can still be the only hit.
    fs::write(&file, b"abcde").unwrap();
    let p = progress();
    let mut batch = Batch::default();
    plan_file(
        stage.path(),
        rel,
        old(&file, None),
        7,
        parts(&[(b"AA", 1), (b"abc", 2), (b"ZZ", 3)]),
        &p,
        &mut batch,
    )
    .unwrap();
    assert_eq!(p.done.load(Ordering::Relaxed), 3);
    assert_eq!(batch.pending.len(), 2);
}

#[test]
fn steam_delta_fresh_install_knows_unique_compressed_bytes_before_first_request() {
    let stage = tempfile::tempdir().unwrap();
    let p = progress();
    let mut batch = Batch::default();
    for (name, end) in [("base.bin", b"BASE"), ("dlc.bin", b"EXTR")] {
        plan_file(
            stage.path(),
            Path::new(name),
            None,
            12,
            parts(&[(b"same", 2), (end, 3), (b"same", 2)]),
            &p,
            &mut batch,
        )
        .unwrap();
    }
    let calls = std::cell::RefCell::new(Vec::new());
    run(transfer(stage.path(), batch, &p, |block| {
        assert_eq!(p.payload().unwrap().1, 8);
        calls.borrow_mut().push(block);
        std::future::ready(Ok(block.to_vec()))
    }))
    .unwrap();
    assert_eq!(calls.borrow().len(), 3);
    assert_eq!(p.payload(), Some((8, 8)));
    assert_eq!(p.done.load(Ordering::Relaxed), 24);
    assert_eq!(
        fs::read(stage.path().join("base.bin")).unwrap(),
        b"sameBASEsame"
    );
    assert_eq!(
        fs::read(stage.path().join("dlc.bin")).unwrap(),
        b"sameEXTRsame"
    );
}

#[test]
fn steam_delta_later_duplicate_supplies_the_only_known_download_size() {
    let stage = tempfile::tempdir().unwrap();
    let p = progress();
    let mut batch = Batch::default();
    plan_file(
        stage.path(),
        Path::new("base"),
        None,
        8,
        parts(&[(b"same", 0), (b"same", 3)]),
        &p,
        &mut batch,
    )
    .unwrap();
    assert_eq!(batch.pending.len(), 1);
    run(transfer(stage.path(), batch, &p, |block| {
        assert_eq!(p.payload(), Some((0, 3)));
        std::future::ready(Ok(block.to_vec()))
    }))
    .unwrap();
    assert_eq!(p.payload(), Some((3, 3)));
    assert_eq!(p.done.load(Ordering::Relaxed), 8);
    assert_eq!(fs::read(stage.path().join("base")).unwrap(), b"samesame");
}

#[test]
fn steam_delta_resume_finds_old_slot_under_a_saved_swap_and_seeds_another_file() {
    let stage = tempfile::tempdir().unwrap();
    let game = tempfile::tempdir().unwrap();
    let p = progress();
    let mut batch = Batch::default();
    plan_file(
        stage.path(),
        Path::new("other.bin"),
        None,
        4,
        parts(&[(b"AAAA", 3)]),
        &p,
        &mut batch,
    )
    .unwrap();
    let rel = Path::new("pack");
    let file = game.path().join(rel);
    fs::write(&file, b"AAAABBBB").unwrap();
    fs::write(stage.path().join(rel), b"BBBB").unwrap();
    plan_file(
        stage.path(),
        rel,
        old(&file, None),
        8,
        parts(&[(b"BBBB", 3), (b"AAAA", 3)]),
        &p,
        &mut batch,
    )
    .unwrap();
    run(transfer(stage.path(), batch, &p, |_| {
        std::future::ready(Err(CONTENT))
    }))
    .unwrap();
    assert_eq!(p.payload(), Some((0, 0)));
    assert_eq!(p.done.load(Ordering::Relaxed), 12);
    assert_eq!(fs::read(stage.path().join("other.bin")).unwrap(), b"AAAA");
    assert_eq!(fs::read(stage.path().join(rel)).unwrap(), b"BBBBAAAA");
    assert_eq!(fs::read(file).unwrap(), b"AAAABBBB");
}

#[test]
fn steam_delta_previous_layout_finds_arbitrary_moves_but_cannot_certify_corruption() {
    let stage = tempfile::tempdir().unwrap();
    let game = tempfile::tempdir().unwrap();
    let p = progress();
    let mut batch = Batch::default();
    let rel = Path::new("archive");
    let file = game.path().join(rel);
    fs::write(&file, b"abCDE??12345").unwrap();
    plan_file(
        stage.path(),
        rel,
        old(&file, Some(&[2, 3, 2, 5])),
        12,
        parts(&[(b"12345", 4), (b"ab", 2), (b"ZZ", 1), (b"CDE", 3)]),
        &p,
        &mut batch,
    )
    .unwrap();
    run(transfer(stage.path(), batch, &p, |bytes| {
        assert_eq!(p.payload(), Some((0, 1)));
        assert_eq!(bytes, b"ZZ");
        std::future::ready(Ok(bytes.to_vec()))
    }))
    .unwrap();
    assert_eq!(fs::read(stage.path().join(rel)).unwrap(), b"12345abZZCDE");
    assert_eq!(fs::read(file).unwrap(), b"abCDE??12345");
}

#[test]
fn steam_delta_keeps_a_short_shifted_suffix_after_a_repacked_header() {
    let stage = tempfile::tempdir().unwrap();
    let game = tempfile::tempdir().unwrap();
    let p = progress();
    let mut batch = Batch::default();
    let rel = Path::new("archive");
    let file = game.path().join(rel);
    fs::write(&file, b"AAAABBBBCCCCDDDDEEEEFFFF").unwrap();
    plan_file(
        stage.path(),
        rel,
        old(&file, None),
        25,
        parts(&[
            (b"xxxx", 2),
            (b"yyyy", 2),
            (b"zzzz", 2),
            (b"tttt", 2),
            (b"!", 1),
            (b"EEEE", 3),
            (b"FFFF", 3),
        ]),
        &p,
        &mut batch,
    )
    .unwrap();
    assert_eq!(p.done.load(Ordering::Relaxed), 8);
    run(transfer(stage.path(), batch, &p, |bytes| {
        std::future::ready(Ok(bytes.to_vec()))
    }))
    .unwrap();
    assert_eq!(p.payload(), Some((9, 9)));
    assert_eq!(
        fs::read(stage.path().join(rel)).unwrap(),
        b"xxxxyyyyzzzztttt!EEEEFFFF"
    );
}

#[test]
fn steam_delta_swaps_resumes_and_counts_only_one_compressed_response_for_duplicates() {
    const MIB: usize = 1024 * 1024;
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let rel = Path::new("RustClient_Data/sharedassets0.assets");
    let installed = root.path().join(rel);
    let saved = stage.path().join(rel);
    fs::create_dir_all(installed.parent().unwrap()).unwrap();
    fs::create_dir_all(saved.parent().unwrap()).unwrap();
    let blocks = (0..5).map(|byte| vec![byte; MIB]).collect::<Vec<_>>();
    let [a, b, c, d, e] = &blocks[..] else {
        unreachable!()
    };
    let original = [a.as_slice(), b, d, d].concat();
    fs::write(&installed, &original).unwrap();
    fs::write(&saved, [vec![0xff; MIB * 2], c.clone()].concat()).unwrap();
    let expected = [b.as_slice(), a, c, d, e, e].concat();
    let chunks = parts(&[(b, 991), (a, 990), (c, 992), (d, 993), (e, 994), (e, 994)]);
    let p = progress();
    let mut requests = Batch::default();
    plan_file(
        stage.path(),
        rel,
        old(&installed, None),
        expected.len() as u64,
        chunks,
        &p,
        &mut requests,
    )
    .unwrap();
    assert_eq!(p.done.load(Ordering::Relaxed), (4 * MIB) as u64);
    assert_eq!(requests.pending.len(), 1);
    assert_eq!(
        requests.pending[0].destinations[0].offsets,
        [(4 * MIB) as u64, (5 * MIB) as u64]
    );
    run(transfer(stage.path(), requests, &p, |data| {
        assert_eq!(p.payload(), Some((0, 994)));
        // A failed attempt affects the wire meter, not confirmed content.
        p.received(210 + 994);
        std::future::ready(Ok(data.to_vec()))
    }))
    .unwrap();
    assert_eq!(p.payload(), Some((994, 994)));
    assert_eq!(p.transferred(), 1204);
    assert_eq!(p.done.load(Ordering::Relaxed), expected.len() as u64);
    assert_eq!(fs::read(&installed).unwrap(), original);
    assert!(valid_file(
        &saved,
        expected.len() as u64,
        &format!("{:x}", Sha1::digest(&expected)),
        &p
    )
    .unwrap());
}

#[test]
fn steam_delta_shifted_tail_and_saved_insertion_are_entirely_local() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let rel = Path::new("pack");
    let installed = root.path().join(rel);
    let saved = stage.path().join(rel);
    fs::write(&installed, b"HEADabcd1234").unwrap();
    fs::write(&saved, b"????!").unwrap();
    let p = progress();
    let mut requests = Batch::default();
    plan_file(
        stage.path(),
        rel,
        old(&installed, None),
        13,
        parts(&[(b"HEAD", 4), (b"!", 2), (b"abcd", 3), (b"1234", 3)]),
        &p,
        &mut requests,
    )
    .unwrap();
    assert!(requests.pending.is_empty());
    run(transfer(stage.path(), requests, &p, |_| {
        std::future::ready(Err(CONTENT))
    }))
    .unwrap();
    assert_eq!(p.payload(), Some((0, 0)));
    assert_eq!(p.done.load(Ordering::Relaxed), 13);
    assert_eq!(fs::read(&saved).unwrap(), b"HEAD!abcd1234");
    assert_eq!(fs::read(&installed).unwrap(), b"HEADabcd1234");
}

#[test]
fn steam_delta_pause_preserves_partial_and_unknown_compression_stays_unknown() {
    let stage = tempfile::tempdir().unwrap();
    let rel = Path::new("pack");
    let saved = stage.path().join(rel);
    fs::write(&saved, b"GOODXXXX").unwrap();
    let p = progress();
    let mut requests = Batch::default();
    plan_file(
        stage.path(),
        rel,
        None,
        12,
        parts(&[(b"GOOD", 1), (b"DATA", 0), (b"TAIL", 2)]),
        &p,
        &mut requests,
    )
    .unwrap();
    assert_eq!(requests.pending.len(), 2);
    let calls = std::cell::Cell::new(0);
    let result = run(transfer(stage.path(), requests, &p, |bytes| {
        calls.set(calls.get() + 1);
        p.stop.store(true, Ordering::Release);
        std::future::ready(Ok(bytes.to_vec()))
    }));
    assert_eq!(result, Err(STOP));
    assert_eq!(calls.get(), 1);
    assert!(!p.fetching.load(Ordering::Acquire));
    assert_eq!(p.payload(), None);
    assert_eq!(p.done.load(Ordering::Relaxed), 4);
    assert_eq!(fs::read(&saved).unwrap(), b"GOODXXXX");
}

#[test]
fn steam_delta_partial_response_never_credits_or_overwrites_a_chunk() {
    let stage = tempfile::tempdir().unwrap();
    let rel = Path::new("pack");
    let saved = stage.path().join(rel);
    fs::write(&saved, b"saved").unwrap();
    let p = progress();
    let mut requests = Batch::default();
    plan_file(
        stage.path(),
        rel,
        None,
        5,
        parts(&[(b"NEWER", 3)]),
        &p,
        &mut requests,
    )
    .unwrap();
    let result = run(transfer(stage.path(), requests, &p, |_| {
        std::future::ready(Ok(b"bad".to_vec()))
    }));
    assert_eq!(result, Err(INCOMPLETE_PAYLOAD));
    assert_eq!(p.payload(), Some((0, 3)));
    assert_eq!(p.done.load(Ordering::Relaxed), 0);
    assert_eq!(fs::read(&saved).unwrap(), b"saved");
}

#[test]
fn steam_delta_does_not_truncate_a_shared_partial_or_installation() {
    let root = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let rel = Path::new("empty");
    let old = root.path().join(rel);
    fs::write(&old, b"preserve").unwrap();
    fs::hard_link(&old, stage.path().join(rel)).unwrap();
    assert!(plan_file(
        stage.path(),
        rel,
        None,
        0,
        parts(&[]),
        &progress(),
        &mut Batch::default()
    )
    .is_err());
    assert_eq!(fs::read(old).unwrap(), b"preserve");
}

#[test]
fn steam_partial_verified_bytes_reduce_network_without_changing_original_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("steamapps/downloading/252490");
    let game = tmp.path().join("steamapps/common/Rust");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&game).unwrap();
    fs::write(
        tmp.path().join("steamapps/appmanifest_252490.acf"),
        r#""AppState" { "appid" "252490" "installdir" "Rust" }"#,
    )
    .unwrap();
    let stage = tempfile::tempdir().unwrap();
    let original = b"bad!MISSgoodok";
    fs::write(dir.join("pack"), original).unwrap();
    let p = progress();
    let mut batch = Batch::default();
    plan_file(
        stage.path(),
        Path::new("pack"),
        None,
        16,
        parts(&[(b"good", 2), (b"next", 3), (b"good", 2), (b"tail", 1)]),
        &p,
        &mut batch,
    )
    .unwrap();
    batch.include_partial(&game, 252490);
    let calls = std::cell::RefCell::new(Vec::new());
    run(transfer(stage.path(), batch, &p, |block| {
        assert_eq!(p.payload().unwrap().1, 4);
        calls.borrow_mut().push(block);
        std::future::ready(Ok(block.to_vec()))
    }))
    .unwrap();
    assert_eq!(calls.into_inner(), [b"next".as_slice(), b"tail".as_slice()]);
    assert_eq!(p.payload(), Some((4, 4)));
    assert_eq!(p.done.load(Ordering::Relaxed), 16);
    assert_eq!(
        fs::read(stage.path().join("pack")).unwrap(),
        b"goodnextgoodtail"
    );
    assert_eq!(fs::read(dir.join("pack")).unwrap(), original);
    assert!(!game.join("pack").exists());
}

#[test]
fn steam_partial_evicted_file_falls_back_and_complete_file_needs_no_download() {
    for present in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("steamapps/downloading/252490");
        fs::create_dir_all(&dir).unwrap();
        let stage = tempfile::tempdir().unwrap();
        let p = progress();
        let mut batch = Batch::default();
        plan_file(
            stage.path(),
            Path::new("a"),
            None,
            4,
            parts(&[(b"same", 2)]),
            &p,
            &mut batch,
        )
        .unwrap();
        plan_file(
            stage.path(),
            Path::new("b"),
            None,
            4,
            parts(&[(b"same", 2)]),
            &p,
            &mut batch,
        )
        .unwrap();
        batch.steam_partial = Some(dir.clone());
        if present {
            fs::write(dir.join("b"), b"same").unwrap();
        }
        run(transfer(stage.path(), batch, &p, |block| {
            assert!(!present);
            std::future::ready(Ok(block.to_vec()))
        }))
        .unwrap();
        assert_eq!(p.payload(), Some(if present { (0, 0) } else { (2, 2) }));
        if present {
            // One successful read, and one additional copy to the other file.
            assert_eq!(p.processed.load(Ordering::Relaxed), 8);
        }
        assert_eq!(p.done.load(Ordering::Relaxed), 8);
        for name in ["a", "b"] {
            assert_eq!(fs::read(stage.path().join(name)).unwrap(), b"same");
        }
    }
}
