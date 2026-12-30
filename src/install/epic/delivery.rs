use super::*;
use egs_api::api::types::download_manifest::{FileChunkPart, FileManifestList};
use std::{
    collections::HashMap,
    future::Future,
    io::{Seek, SeekFrom},
};
use tokio::task::JoinSet;

mod imports;
#[cfg(test)]
mod tests;

const STREAMS: usize = 4;

#[derive(Clone, Copy)]
struct Span {
    target: usize,
    position: u64,
    start: usize,
    len: usize,
}

impl Span {
    fn write(self, out: &mut fs::File, data: &[u8], progress: &Progress) -> Result<()> {
        progress.check()?;
        out.seek(SeekFrom::Start(self.position))
            .map_err(|_| DISK_ERROR)?;
        write_part(out, data, self.start, self.len, progress)
    }
}

// All slices of one GUID share a request, even if they are far apart.
struct Need<'a> {
    part: &'a FileChunkPart,
    hash: Option<&'a str>,
    spans: Vec<Span>,
}

impl Need<'_> {
    fn write(&mut self, out: &mut fs::File, data: &[u8], progress: &Progress) -> Result<()> {
        for span in self.spans.drain(..) {
            span.write(out, data, progress)?;
        }
        Ok(())
    }

    fn resume(
        &mut self,
        out: &mut fs::File,
        saved: u64,
        buf: &mut Vec<u8>,
        progress: &Progress,
    ) -> Result<()> {
        for (i, span) in self.spans.iter().copied().enumerate() {
            if span.start != 0 || span.position + span.len as u64 > saved {
                continue;
            }
            progress.check()?;
            out.seek(SeekFrom::Start(span.position))
                .map_err(|_| DISK_ERROR)?;
            if reuse_chunk(out, span.position, span.len, self.hash, buf, progress)? {
                progress.verified(span.len as u64);
                self.spans.swap_remove(i);
                return self.write(out, buf, progress);
            }
        }
        Ok(())
    }
}

// BuildPatch may split one complete chunk into adjacent parts. Coalesce only
// consecutive source and destination ranges so a digest still proves every
// byte we reuse from a stage or installed archive.
fn runs(file: &FileManifestList) -> impl Iterator<Item = (&FileChunkPart, u128)> {
    let mut parts = file.file_chunk_parts.iter().peekable();
    std::iter::from_fn(move || {
        let first = parts.next()?;
        let mut len = first.size;
        while let Some(next) = parts.peek() {
            if first.guid != next.guid || first.offset.checked_add(len) != Some(next.offset) {
                break;
            }
            let Some(total) = len.checked_add(next.size) else {
                break;
            };
            len = total;
            parts.next();
        }
        Some((first, len))
    })
}

fn plan<'a>(
    file: &'a FileManifestList,
    manifest: &'a DownloadManifest,
    progress: &Progress,
    target: usize,
) -> Result<Vec<Need<'a>>> {
    let mut needs = Vec::new();
    let mut indices = HashMap::new();
    let mut position = 0u64;
    for (part, size) in runs(file) {
        progress.check()?;
        let start = usize::try_from(part.offset).map_err(|_| PATH_ERROR)?;
        let len = usize::try_from(size).map_err(|_| PATH_ERROR)?;
        if start.checked_add(len).is_none_or(|end| end > MAX_CHUNK) {
            return Err(PATH_ERROR);
        }
        let index = *indices.entry(&part.guid).or_insert_with(|| {
            let hash = manifest
                .chunk_sha_list
                .as_ref()
                .and_then(|v| v.get(&part.guid))
                .map(String::as_str);
            needs.push(Need {
                part,
                hash,
                spans: Vec::new(),
            });
            needs.len() - 1
        });
        needs[index].spans.push(Span {
            target,
            position,
            start,
            len,
        });
        position = position.checked_add(len as u64).ok_or(PATH_ERROR)?;
    }
    if u128::from(position) != file.size() {
        return Err("Неполный список частей файла Epic Games");
    }
    Ok(needs)
}

// Read each candidate range of the installed archive once. Index *wanted*
// digests so an aligned move or swap costs no additional download or read.
// The old handle is read-only. Only the staged file receives writes.
fn reuse_installed(
    file: &FileManifestList,
    needs: &mut [Need<'_>],
    target: usize,
    observed: &mut HashMap<[u8; 20], Span>,
    mut old: fs::File,
    out: &mut fs::File,
    buf: &mut Vec<u8>,
    progress: &Progress,
) -> Result<()> {
    let mut wanted = HashMap::<String, Vec<usize>>::new();
    for (i, need) in needs.iter().enumerate() {
        if !need.spans.is_empty() {
            if let Some(hash) = usable_digest(need.hash) {
                wanted.entry(hash.to_ascii_lowercase()).or_default().push(i);
            }
        }
    }
    let mut position = 0u64;
    let size = old.metadata().map_err(|_| DISK_ERROR)?.len();
    for (part, length) in runs(file) {
        if wanted.is_empty() {
            break;
        }
        progress.check()?;
        // All lengths and offsets were bounded by plan().
        let len = length as usize;
        let start = position;
        position += len as u64;
        if position > size {
            break;
        }
        if part.offset != 0 || len == 0 {
            continue;
        }
        buf.resize(len, 0);
        if old.seek(SeekFrom::Start(start)).is_err() || !read_candidate(&mut old, buf, progress)? {
            break;
        }
        let digest = Sha1::digest(&*buf);
        // A repacked archive can exchange blocks with another one. Keep
        // offsets, never bodies, and verify again when a later file needs it.
        observed.entry(digest.into()).or_insert(Span {
            target,
            position: start,
            start: 0,
            len,
        });
        if let Some(matches) = wanted.remove(&format!("{digest:x}")) {
            for i in matches {
                needs[i].write(out, buf, progress)?;
            }
        }
    }
    Ok(())
}

// Track offsets rather than open files or chunk bodies. An update can involve
// many small files and one GUID can supply slices to any number of them.
#[derive(Default)]
pub(super) struct Plan<'a> {
    needs: Vec<Need<'a>>,
    indices: HashMap<&'a str, usize>,
    sources: HashMap<&'a str, (bool, Span)>,
    observed: HashMap<[u8; 20], Span>,
}

#[derive(Default)]
pub(super) struct Stage {
    files: Vec<PathBuf>,
    // Manifest index, staged index and final length for files needing writes.
    changed: Vec<(usize, usize, u64)>,
}

impl Stage {
    pub(super) fn finish(self, job: &Install) -> Result<Vec<PathBuf>> {
        for (_, index, bytes) in self.changed {
            job.progress.check()?;
            let path = checked(&job.stage, &self.files[index])?;
            let out = partial_file(&path, true)?.ok_or(DISK_ERROR)?;
            out.set_len(bytes).map_err(|_| DISK_ERROR)?;
        }
        Ok(self.files)
    }
}

fn complete_partial(
    path: &Path,
    bytes: u64,
    expected: &str,
    inspected: u64,
    progress: &Progress,
) -> Result<bool> {
    let Some(mut input) = partial_file(path, false)? else {
        return Ok(false);
    };
    if input.metadata().map_err(|_| DISK_ERROR)?.len() != bytes {
        return Ok(false);
    }
    let start = progress.processed.load(Ordering::Relaxed);
    matches_contents_while(&mut input, expected, Some(&progress.processed), || {
        progress.check()?;
        let read = progress
            .processed
            .load(Ordering::Relaxed)
            .saturating_sub(start);
        progress
            .scanning
            .fetch_max(inspected.saturating_add(read.min(bytes)), Ordering::Relaxed);
        Ok(())
    })
}

impl<'a> Plan<'a> {
    // Check the entire disk budget before copying even the first local range.
    // A verified, complete partial will only be renamed, including when its
    // compressed or sparse allocation is smaller than its logical size.
    pub(super) fn prepare(
        &mut self,
        job: &Install,
        manifest: &'a DownloadManifest,
        payload: &mut transaction::Payload,
        mut reserve: impl FnMut(&Path, u64) -> Result<()>,
    ) -> Result<Stage> {
        let progress = &job.progress;
        let mut stage = Stage::default();
        let mut inspected = 0u64;
        let mut pending = 0u64;
        for (index, file) in manifest.file_manifest_list.iter().enumerate() {
            progress.check()?;
            let bytes = u64::try_from(file.size()).map_err(|_| PATH_ERROR)?;
            let rel = relative(&file.filename)?;
            let path = checked(&job.dir, &rel)?;
            if payload.examine(&rel, &path, bytes, &file.file_hash, progress)? {
                progress.verified(bytes);
                self.verified(index, file, false, progress)?;
            } else {
                let partial = checked(&job.stage, &rel)?;
                if complete_partial(&partial, bytes, &file.file_hash, inspected, progress)? {
                    progress.verified(bytes);
                    self.verified(index, file, true, progress)?;
                } else {
                    reserve(&rel, bytes)?;
                    stage.changed.push((index, stage.files.len(), bytes));
                    pending = pending.checked_add(bytes).ok_or(PATH_ERROR)?;
                }
                stage.files.push(rel);
            }
            inspected = inspected.checked_add(bytes).ok_or(PATH_ERROR)?;
            progress.scanning.store(inspected, Ordering::Relaxed);
        }

        let mut scanned = 0;
        for &(index, staged, bytes) in &stage.changed {
            progress.check()?;
            progress.check_position(LocalCheck::Blocks, scanned, pending);
            let rel = &stage.files[staged];
            let path = checked(&job.dir, rel)?;
            let partial = checked(&job.stage, rel)?;
            fs::create_dir_all(partial.parent().ok_or(PATH_ERROR)?).map_err(|_| DISK_ERROR)?;
            let mut out = match partial_file(&partial, true)? {
                Some(file) => file,
                None => fs::File::create_new(&partial).map_err(|_| DISK_ERROR)?,
            };
            self.scan(
                index,
                &manifest.file_manifest_list[index],
                manifest,
                partial_file(&path, false)?,
                &mut out,
                progress,
            )?;
            scanned += bytes;
        }
        progress.check_position(LocalCheck::Blocks, scanned, pending);
        Ok(stage)
    }

    fn source(&mut self, guid: &'a str, staged: bool, span: Span) {
        if span.start == 0
            && self
                .sources
                .get(guid)
                .is_none_or(|(_, prior)| prior.len < span.len)
        {
            self.sources.insert(guid, (staged, span));
        }
    }

    // Whole-file verification does not prove a partial slice is a full chunk.
    // These are candidates only. Resolve them against the chunk digest below.
    pub(super) fn verified(
        &mut self,
        target: usize,
        file: &'a FileManifestList,
        staged: bool,
        progress: &Progress,
    ) -> Result<()> {
        let mut position = 0u64;
        for (part, size) in runs(file) {
            progress.check()?;
            let len = usize::try_from(size).map_err(|_| PATH_ERROR)?;
            if part.offset == 0 && len <= MAX_CHUNK {
                self.source(
                    &part.guid,
                    staged,
                    Span {
                        target,
                        position,
                        start: 0,
                        len,
                    },
                );
            }
            position = position.checked_add(len as u64).ok_or(PATH_ERROR)?;
        }
        Ok(())
    }

    pub(super) fn scan(
        &mut self,
        target: usize,
        file: &'a FileManifestList,
        manifest: &'a DownloadManifest,
        old: Option<fs::File>,
        out: &mut fs::File,
        progress: &Progress,
    ) -> Result<()> {
        let mut local = plan(file, manifest, progress, target)?;
        let saved = out.metadata().map_err(|_| DISK_ERROR)?.len();
        let mut buf = Vec::new();
        let mut candidates = Vec::new();
        if saved != 0 || old.is_some() {
            for (index, need) in local.iter_mut().enumerate() {
                progress.check()?;
                if usable_digest(need.hash).is_none() {
                    continue;
                }
                if let Some(span) = need
                    .spans
                    .iter()
                    .filter(|s| s.start == 0)
                    .max_by_key(|s| s.len)
                {
                    candidates.push((index, *span));
                }
                if saved != 0 {
                    need.resume(out, saved, &mut buf, progress)?;
                }
            }
            if let Some(old) = old {
                reuse_installed(
                    file,
                    &mut local,
                    target,
                    &mut self.observed,
                    old,
                    out,
                    &mut buf,
                    progress,
                )?;
            }
            for (index, span) in candidates {
                let need = &local[index];
                if need.spans.is_empty() {
                    self.source(&need.part.guid, true, span);
                }
            }
        }
        for need in local.into_iter().filter(|n| !n.spans.is_empty()) {
            progress.check()?;
            if let Some(&index) = self.indices.get(need.part.guid.as_str()) {
                self.needs[index].spans.extend(need.spans);
            } else {
                self.indices.insert(&need.part.guid, self.needs.len());
                self.needs.push(need);
            }
        }
        Ok(())
    }

    pub(super) async fn transfer<F: Future<Output = Result<Vec<u8>>> + Send + 'static>(
        self,
        job: &Install,
        manifest: &DownloadManifest,
        fetch: impl FnMut(&FileChunkPart, Option<&str>) -> F,
    ) -> Result<()> {
        let Self {
            mut needs,
            sources,
            observed,
            indices,
        } = self;
        drop(indices);
        let progress = &job.progress;
        let path = |index: usize, root: &Path| {
            let file = manifest.file_manifest_list.get(index).ok_or(PATH_ERROR)?;
            checked(root, &relative(&file.filename)?)
        };
        let mut active: Option<(usize, fs::File)> = None;
        let mut write = |span: Span, data: &[u8]| {
            if active
                .as_ref()
                .is_none_or(|(index, _)| *index != span.target)
            {
                let file =
                    partial_file(&path(span.target, &job.stage)?, true)?.ok_or(DISK_ERROR)?;
                active = Some((span.target, file));
            }
            let (_, out) = active.as_mut().ok_or(DISK_ERROR)?;
            span.write(out, data, progress)
        };
        let mut buf = Vec::new();
        for need in &mut needs {
            progress.check()?;
            let Some(hash) = imports::digest(need.hash) else {
                continue;
            };
            let candidates = [
                sources.get(need.part.guid.as_str()).copied(),
                observed.get(&hash).copied().map(|span| (false, span)),
            ];
            for (staged, source) in candidates.into_iter().flatten() {
                let root = if staged { &job.stage } else { &job.dir };
                let Some(mut file) = partial_file(&path(source.target, root)?, false)? else {
                    continue;
                };
                file.seek(SeekFrom::Start(source.position))
                    .map_err(|_| DISK_ERROR)?;
                if reuse_chunk(
                    &mut file,
                    source.position,
                    source.len,
                    need.hash,
                    &mut buf,
                    progress,
                )? {
                    for span in need.spans.drain(..) {
                        write(span, &buf)?;
                    }
                    break;
                }
            }
        }
        drop(buf);
        drop(sources);
        drop(observed);
        needs.retain(|n| !n.spans.is_empty());
        if !needs.is_empty() {
            imports::reuse(job, manifest, &mut needs, &mut write)?;
            needs.retain(|n| !n.spans.is_empty());
        }
        fetch_missing(needs, manifest, progress, fetch, write).await
    }
}

// BuildPatch's encoded file length includes the chunk header. Missing or
// invalid size hints leave the network total unknown. The decoder still checks
// the actual header, GUID, payload bounds and digest on every mirror attempt.
pub(super) fn encoded_size(manifest: &DownloadManifest, id: &str) -> Option<u64> {
    let n = u64::try_from(*manifest.chunk_filesize_list.get(id)?).ok()?;
    (n > 41 && n <= MAX_CHUNK_BODY as u64).then_some(n)
}

async fn fetch_missing<F: Future<Output = Result<Vec<u8>>> + Send + 'static>(
    mut needs: Vec<Need<'_>>,
    manifest: &DownloadManifest,
    progress: &Progress,
    mut fetch: impl FnMut(&FileChunkPart, Option<&str>) -> F,
    mut write: impl FnMut(Span, &[u8]) -> Result<()>,
) -> Result<()> {
    progress.check()?;
    let total = needs.iter().try_fold(0u64, |sum, need| {
        sum.checked_add(encoded_size(manifest, &need.part.guid)?)
    });
    if let Some(total) = total {
        progress.set_download_bytes(total);
    }
    if needs.is_empty() {
        return Ok(());
    }
    progress.begin_depot();
    // Only the coordinator writes files. Dropping this set cancels any
    // outstanding requests on pause, validation failure or disk error.
    let mut pending = JoinSet::new();
    let mut next = 0;
    while next < needs.len() || !pending.is_empty() {
        progress.check()?;
        while next < needs.len() && pending.len() < progress.limit.streams(STREAMS) {
            progress.check()?;
            let index = next;
            next += 1;
            let need = &needs[index];
            let request = fetch(need.part, need.hash);
            pending.spawn(async move { (index, request.await) });
        }
        let Some(result) = pending.join_next().await else {
            break;
        };
        progress.check()?;
        let (index, data) = result.map_err(|_| "Не удалось загрузить часть игры Epic Games")?;
        let data = data?;
        let need = &mut needs[index];
        if need
            .spans
            .iter()
            .any(|span| span.start + span.len > data.len())
        {
            return Err(PATH_ERROR);
        }
        for span in need.spans.drain(..) {
            write(span, &data)?;
        }
        if let Some(bytes) = encoded_size(manifest, &need.part.guid) {
            progress.downloaded(bytes);
        }
    }
    Ok(())
}
