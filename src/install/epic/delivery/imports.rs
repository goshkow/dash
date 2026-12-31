//! An imported game may have no DASH inventory. An older local BuildPatch
//! manifest supplies possible locations only. The authorized manifest alone
//! supplies the hashes, destinations, selection, and download plan.
use super::*;
use std::collections::HashSet;

type Hash = [u8; 20];
// Only negative results survive between manifests. A different offset,
// length or expected digest is a different candidate, never proof of data.
type Failed = HashSet<(Arc<str>, u64, u64, Hash)>;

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

fn candidate(root: &Path, name: &str) -> Option<(fs::File, Arc<str>)> {
    let rel = relative(name).ok()?;
    if rel
        .components()
        .next()?
        .as_os_str()
        .eq_ignore_ascii_case(".egstore")
    {
        return None;
    }
    let file = partial_file(&checked(root, &rel).ok()?, false).ok()??;
    Some((file, rel.to_str()?.to_lowercase().into()))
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
    let mut failed = Failed::new();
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
        // A DLC or patch may satisfy only some requests. Keep looking for
        // the rest within the same byte and file budgets.
        reuse_layout(job, current, &old, needs, &mut failed, write)?;
        if needs.iter().all(|n| n.spans.is_empty()) {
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
    failed: &mut Failed,
    write: &mut impl FnMut(Span, &[u8]) -> Result<()>,
) -> Result<()> {
    let p = &job.progress;
    let mut files = HashMap::<(Hash, u128), Vec<(usize, usize)>>::new();
    let mut targets = HashMap::new();
    for (i, need) in needs.iter().enumerate() {
        p.check()?;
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
        if files.is_empty() {
            break;
        }
        // A renamed file can consist entirely of partial chunks. Verify
        // the complete source against the new file hash before using slices.
        let Some(hash) = digest(Some(&old_file.file_hash)) else {
            continue;
        };
        let key = (hash, old_file.size());
        let Some(indices) = files.get(&key) else {
            continue;
        };
        let Some((mut file, path)) = candidate(&job.dir, &old_file.filename) else {
            continue;
        };
        let Ok(len) = u64::try_from(key.1) else {
            continue;
        };
        let range = (path, 0, len, hash);
        if failed.contains(&range) || !file.metadata().is_ok_and(|m| m.len() == len) {
            continue;
        }
        if !matches_contents(&mut file, &old_file.file_hash, Some(p)).unwrap_or(false) {
            p.check()?;
            failed.insert(range);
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
    let mut wanted = HashMap::<Hash, Vec<usize>>::new();
    for (i, need) in needs.iter_mut().enumerate() {
        p.check()?;
        need.spans.retain(|span| span.len != 0);
        if !need.spans.is_empty() {
            if let Some(hash) = digest(need.hash) {
                wanted.entry(hash).or_default().push(i);
            }
        }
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
            let Some((file, path)) =
                source.get_or_insert_with(|| candidate(&job.dir, &old_file.filename))
            else {
                break;
            };
            let range = (path.clone(), start, length, hash);
            if failed.contains(&range) {
                continue;
            }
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
                failed.insert(range);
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
