//! An imported game may have no DASH inventory. An older local BuildPatch
//! manifest supplies possible locations only. The authorized manifest alone
//! supplies the hashes, destinations, selection, and download plan.
use super::*;

type Hash = [u8; 20];

pub(super) fn digest(hash: Option<&str>) -> Option<Hash> {
    let text = usable_digest(hash)?;
    if !text.is_ascii() {
        return None;
    }
    let mut bytes = [0; 20];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

fn candidate(root: &Path, name: &str) -> Option<fs::File> {
    let rel = relative(name).ok()?;
    if rel
        .components()
        .next()?
        .as_os_str()
        .eq_ignore_ascii_case(".egstore")
    {
        return None;
    }
    partial_file(&checked(root, &rel).ok()?, false).ok()?
}

pub(super) fn reuse(
    job: &Install,
    current: &DownloadManifest,
    needs: &mut [Need<'_>],
    write: &mut impl FnMut(Span, &[u8]) -> Result<()>,
) -> Result<()> {
    let Ok(store) = checked(&job.dir, Path::new(".egstore")) else {
        return Ok(());
    };
    let Ok(files) = fs::read_dir(store) else {
        return Ok(());
    };
    if current.app_name_string.is_empty() {
        return Ok(());
    }
    let mut budget = MAX_MANIFEST as u64;
    let mut paths: Vec<_> = files
        .take(128)
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("manifest"))
        })
        .map(|path| {
            let mtime = path.metadata().and_then(|m| m.modified()).ok();
            (mtime, path)
        })
        .collect();
    // Sort newest first so stale or DLC manifests never shadow the active build.
    paths.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in paths.into_iter().take(8) {
        job.progress.check()?;
        let Ok(Some(file)) = partial_file(&path, false) else {
            continue;
        };
        let Ok(meta) = file.metadata() else { continue };
        if meta.len() == 0 || meta.len() > budget {
            continue;
        }
        budget -= meta.len();
        let mut bytes = vec![0; meta.len() as usize];
        if !read_candidate(&mut &file, &mut bytes, &job.progress)? {
            continue;
        }
        let Some(old) = manifest::parse(&bytes) else {
            continue;
        };
        if old.b_is_file_data {
            continue;
        }
        drop(bytes);
        // Reuse by verified file/chunk SHA-1 regardless of BuildPatch app_name aliases.
        let before = needs.iter().filter(|n| !n.spans.is_empty()).count();
        reuse_layout(job, current, &old, needs, write)?;
        if needs.iter().filter(|n| !n.spans.is_empty()).count() < before {
            break;
        }
    }
    Ok(())
}

fn reuse_layout(
    job: &Install,
    current: &DownloadManifest,
    old: &DownloadManifest,
    needs: &mut [Need<'_>],
    write: &mut impl FnMut(Span, &[u8]) -> Result<()>,
) -> Result<()> {
    let p = &job.progress;
    let mut wanted = HashMap::<Hash, Vec<usize>>::new();
    let mut files = HashMap::<(Hash, u128), Vec<(usize, usize)>>::new();
    let mut targets = HashMap::new();
    for (i, need) in needs.iter().enumerate() {
        p.check()?;
        if let Some(hash) = digest(need.hash) {
            wanted.entry(hash).or_default().push(i);
        }
        for (j, span) in need.spans.iter().enumerate() {
            let file = current
                .file_manifest_list
                .get(span.target)
                .ok_or(PATH_ERROR)?;
            // FileManifestList::size walks all its parts. Compute the key
            // only once even for a multi-gigabyte archive.
            if let Some(key) = *targets
                .entry(span.target)
                .or_insert_with(|| digest(Some(&file.file_hash)).map(|hash| (hash, file.size())))
            {
                files.entry(key).or_default().push((i, j));
            }
        }
    }
    let mut buf = Vec::new();
    for old_file in &old.file_manifest_list {
        p.check()?;
        // A renamed file can consist entirely of partial chunks. Verify
        // the complete source against the new file hash before using slices.
        let Some(hash) = digest(Some(&old_file.file_hash)) else {
            continue;
        };
        let key = (hash, old_file.size());
        let Some(indices) = files.get(&key) else {
            continue;
        };
        let Some(mut file) = candidate(&job.dir, &old_file.filename) else {
            continue;
        };
        if !file.metadata().is_ok_and(|m| u128::from(m.len()) == key.1)
            || !matches_contents(&mut file, &old_file.file_hash, Some(p)).unwrap_or(false)
        {
            p.check()?;
            continue;
        }
        for &(i, j) in indices {
            let span = &mut needs[i].spans[j];
            buf.resize(span.len, 0);
            if file.seek(SeekFrom::Start(span.position)).is_ok()
                && read_candidate(&mut file, &mut buf, p)?
            {
                write(Span { start: 0, ..*span }, &buf)?;
                span.len = 0;
            }
        }
        files.remove(&key);
    }
    drop(files);
    drop(targets);
    for need in needs.iter_mut() {
        need.spans.retain(|span| span.len != 0);
    }
    for old_file in &old.file_manifest_list {
        p.check()?;
        if wanted.is_empty() {
            break;
        }
        let mut position = 0u64;
        let mut source = None;
        for (part, size) in runs(old_file) {
            p.check()?;
            let start = position;
            let Ok(length) = u64::try_from(size) else {
                break;
            };
            let Some(end) = position.checked_add(length) else {
                break;
            };
            position = end;
            if part.offset != 0 || length == 0 || length > MAX_CHUNK as u64 {
                continue;
            }
            let Some(hash) = digest(
                old.chunk_sha_list
                    .as_ref()
                    .and_then(|list| list.get(&part.guid))
                    .map(String::as_str),
            ) else {
                continue;
            };
            let Some(indices) = wanted.get(&hash) else {
                continue;
            };
            if indices.iter().all(|&i| needs[i].spans.is_empty()) {
                continue;
            }
            let Some(file) = source.get_or_insert_with(|| candidate(&job.dir, &old_file.filename))
            else {
                break;
            };
            if file.seek(SeekFrom::Start(start)).is_err()
                || !reuse_chunk(
                    file,
                    start,
                    length as usize,
                    needs[indices[0]].hash,
                    &mut buf,
                    p,
                )?
            {
                continue;
            }
            for &i in indices {
                for span in needs[i].spans.drain(..) {
                    write(span, &buf)?;
                }
            }
            wanted.remove(&hash);
        }
    }
    Ok(())
}
