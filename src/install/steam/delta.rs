//! Resolve the local part of every Steam depot before starting content I/O.
//! Only the offsets of missing chunks survive the scan, never their bodies.
use super::*;
use futures_util::{stream, StreamExt};
use sha1::{Digest, Sha1};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    io::{Seek, SeekFrom},
};
#[cfg(test)]
mod tests;

type ChunkId = (u32, [u8; 20]);
type Fetch<'a> = (
    &'a steam_cdn::ManifestFile,
    &'a [u8; 32],
    &'a steam_cdn::ChunkData,
);

pub(super) struct Part<T> {
    id: ChunkId,
    offset: u64,
    compressed: u32,
    fetch: T,
}

impl<'a> Part<Fetch<'a>> {
    pub(super) fn from_manifest(
        file: &'a steam_cdn::ManifestFile,
        key: &'a [u8; 32],
        chunk: &'a steam_cdn::ChunkData,
    ) -> Result<Self> {
        Ok(Self {
            id: (
                chunk.original_size(),
                chunk.sha().try_into().map_err(|_| INVALID_FILE_HASH)?,
            ),
            offset: chunk.offset(),
            compressed: chunk.compressed_size(),
            fetch: (file, key, chunk),
        })
    }
}

struct Destination {
    rel: Arc<PathBuf>,
    offsets: Vec<u64>,
}

struct Request<T> {
    id: ChunkId,
    destinations: Vec<Destination>,
    compressed: u32,
    fetch: T,
}

pub(super) struct Prior<'a> {
    pub file: fs::File,
    pub root: &'a Path,
    pub rel: &'a Path,
    // The old layout belongs to the destination, never to a rename hint.
    pub destination_lengths: Option<&'a [u32]>,
}

struct Local {
    base: Arc<PathBuf>,
    rel: Arc<PathBuf>,
    offset: u64,
}

// Keep mount order for sequential writes. The same decoded block can occur
// in several files, possibly even in another already-authorized depot.
pub(super) struct Batch<T> {
    pending: Vec<Request<T>>,
    positions: HashMap<ChunkId, usize>,
    local: HashMap<ChunkId, Local>,
    inspected: u64,
    changed_bytes: u64,
    steam_partial: Option<PathBuf>,
}

impl<T> Default for Batch<T> {
    fn default() -> Self {
        Self {
            pending: Vec::new(),
            positions: HashMap::new(),
            local: HashMap::new(),
            inspected: 0,
            changed_bytes: 0,
            steam_partial: None,
        }
    }
}

impl<T> Batch<T> {
    pub(super) fn begin_matching(&mut self, changed_bytes: u64, progress: &Progress) {
        self.changed_bytes = changed_bytes;
        progress.check_position(LocalCheck::Blocks, 0, changed_bytes);
    }

    pub(super) fn verified<'a>(
        &mut self,
        root: &Path,
        rel: &Path,
        parts: impl Iterator<Item = &'a Part<T>>,
    ) where
        T: 'a,
    {
        let base = Arc::new(root.to_owned());
        let rel = Arc::new(rel.to_owned());
        for part in parts {
            self.local.entry(part.id).or_insert_with(|| Local {
                base: base.clone(),
                rel: rel.clone(),
                offset: part.offset,
            });
        }
    }

    fn request(&mut self, part: Part<T>, dest: Option<Destination>) {
        if let Some(&index) = self.positions.get(&part.id) {
            let request = &mut self.pending[index];
            if let Some(dest) = dest {
                request.destinations.push(dest);
            }
            if request.compressed == 0 && part.compressed != 0 {
                request.compressed = part.compressed;
                request.fetch = part.fetch;
            }
        } else if let Some(dest) = dest {
            self.positions.insert(part.id, self.pending.len());
            self.pending.push(Request {
                id: part.id,
                destinations: vec![dest],
                compressed: part.compressed,
                fetch: part.fetch,
            });
        }
    }

    pub(super) fn include_partial(&mut self, game: &Path, app: u32) {
        if !self.pending.is_empty() {
            self.steam_partial = partial::find(game, app);
        }
    }

    fn missing(self, stage: &Path, progress: &Progress) -> Result<Vec<Request<T>>> {
        let mut missing = Vec::new();
        let mut buf = Vec::new();
        // Reusing a chunk from a different file can itself require large
        // copies. Track each destination without counting it as a download.
        let reuse_bytes = self
            .pending
            .iter()
            .filter(|r| self.local.contains_key(&r.id))
            .map(|r| {
                r.destinations
                    .iter()
                    .map(|d| d.offsets.len() as u64)
                    .sum::<u64>()
                    * u64::from(r.id.0)
            })
            .sum();
        let mut copied = 0;
        for request in self.pending {
            progress.check()?;
            if let Some(local) = self.local.get(&request.id) {
                progress.check_position(LocalCheck::Reuse, copied, reuse_bytes);
                let path = checked(&local.base, &local.rel)?;
                let reused = match partial_file(&path, false) {
                    Ok(Some(mut file)) => {
                        match read_id(&mut file, local.offset, request.id.0, &mut buf, progress) {
                            Ok(id) if id == request.id => true,
                            Err(e) if e == STOP => return Err(STOP),
                            _ => false,
                        }
                    }
                    Err(e) if e == STOP => return Err(STOP),
                    _ => false,
                };
                if reused {
                    for dest in request.destinations {
                        let mut out = output(stage, &dest.rel)?;
                        for offset in dest.offsets {
                            write(&mut out, offset, &buf, progress)?;
                            let len = u64::from(request.id.0);
                            progress.verified(len);
                            copied += len;
                            progress.check_position(LocalCheck::Reuse, copied, reuse_bytes);
                        }
                    }
                    continue;
                }
                // A stale local candidate is resolved by the network plan.
                for dest in &request.destinations {
                    copied += u64::from(request.id.0) * dest.offsets.len() as u64;
                }
                progress.check_position(LocalCheck::Reuse, copied, reuse_bytes);
            }
            missing.push(request);
        }
        if let Some(root) = self.steam_partial {
            reuse_partial(&root, stage, missing, progress)
        } else {
            Ok(missing)
        }
    }
}

// Only try the destination offsets in Steam's partial copy. There is no
// published layout for that copy, and even the size can change while we
// read. A short read or a bad hash leaves the network request in the plan.
fn reuse_partial<T>(
    root: &Path,
    stage: &Path,
    pending: Vec<Request<T>>,
    progress: &Progress,
) -> Result<Vec<Request<T>>> {
    let total = pending
        .iter()
        .map(|r| {
            r.destinations
                .iter()
                .map(|d| d.offsets.len() as u64)
                .sum::<u64>()
                * u64::from(r.id.0)
        })
        .sum::<u64>();
    let mut remaining = Vec::new();
    let mut input: Option<(Arc<PathBuf>, Option<fs::File>)> = None;
    let mut output_file: Option<(Arc<PathBuf>, fs::File)> = None;
    let mut buf = Vec::new();
    let mut done = 0;
    for request in pending {
        let len = u64::from(request.id.0);
        let mut matched = false;
        for dest in &request.destinations {
            progress.check()?;
            if !matched {
                if input.as_ref().is_none_or(|(last, _)| *last != dest.rel) {
                    input = Some((dest.rel.clone(), partial::open(root, &dest.rel)));
                }
                if let Some((_, Some(file))) = &mut input {
                    for (n, &offset) in dest.offsets.iter().enumerate() {
                        let position = done + n as u64 * len;
                        progress.check_position(LocalCheck::Saved, position, total);
                        match read_id(file, offset, request.id.0, &mut buf, progress) {
                            Ok(id) if id == request.id => {
                                matched = true;
                                break;
                            }
                            Err(STOP) => return Err(STOP),
                            Err(_) => break,
                            Ok(_) => {}
                        }
                    }
                }
            }
            done += len * dest.offsets.len() as u64;
        }
        if matched {
            // One verified copy supplies all duplicate positions. Only
            // writes to DASH staging count toward file completion.
            write_copies(
                stage,
                &mut output_file,
                &request.destinations,
                &buf,
                None,
                progress,
            )?;
        } else {
            remaining.push(request);
        }
        progress.check_position(LocalCheck::Saved, done, total);
    }
    Ok(remaining)
}

fn output(stage: &Path, rel: &Path) -> Result<fs::File> {
    let path = checked(stage, rel)?;
    if let Some(file) = partial_file(&path, true)? {
        return Ok(file);
    }
    fs::create_dir_all(path.parent().ok_or(PATH_ERROR)?).map_err(|_| DISK_ERROR)?;
    fs::File::create_new(path).map_err(|_| DISK_ERROR)
}

fn write(file: &mut fs::File, offset: u64, buf: &[u8], progress: &Progress) -> Result<()> {
    progress.check()?;
    file.seek(SeekFrom::Start(offset))
        .and_then(|_| file.write_all(buf))
        .map_err(|_| DISK_ERROR)
}

#[derive(Clone, Copy, PartialEq)]
enum CopyOrigin<T> {
    Saved(T),
    Local,
    Downloaded,
}

fn write_copies(
    stage: &Path,
    current: &mut Option<(Arc<PathBuf>, fs::File)>,
    destinations: &[Destination],
    data: &[u8],
    compressed: Option<u32>,
    progress: &Progress,
) -> Result<()> {
    let origin = if let Some(bytes) = compressed {
        // The CDN already verified this unique response. A disk failure
        // cannot undo the download or certify an unwritten destination.
        progress.downloaded(u64::from(bytes));
        CopyOrigin::Downloaded
    } else {
        CopyOrigin::Local
    };
    let writes = destinations.iter().map(|d| d.offsets.len()).sum();
    let copies = destinations
        .iter()
        .flat_map(|dest| dest.offsets.iter().map(move |&off| (&dest.rel, off)));
    copy_series(
        progress,
        copies,
        writes,
        origin,
        data.len() as u64,
        Instant::now,
        |(rel, offset)| {
            if current.as_ref().is_none_or(|(last, _)| last != rel) {
                *current = Some((rel.clone(), output(stage, rel)?));
            }
            let (_, out) = current.as_mut().ok_or(DISK_ERROR)?;
            write(out, offset, data, progress)
        },
    )
}

// A single validated block can fill thousands of positions in this file.
// Keep short runs on the scan cursor. For slow runs temporarily show only
// the bytes being written, excluding the already saved source, if any.
fn copy_repeated(
    progress: &Progress,
    offsets: Vec<u64>,
    saved: Option<u64>,
    len: u64,
    now: impl FnMut() -> Instant,
    put: impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    let writes = offsets.len() - usize::from(saved.is_some());
    let origin = saved.map_or(CopyOrigin::Local, CopyOrigin::Saved);
    copy_series(progress, offsets.into_iter(), writes, origin, len, now, put)
}

// Count a local read only once. Network responses have no prior disk read.
fn copy_series<T: Copy + PartialEq>(
    progress: &Progress,
    mut offsets: impl Iterator<Item = T>,
    writes: usize,
    origin: CopyOrigin<T>,
    len: u64,
    mut now: impl FnMut() -> Instant,
    mut put: impl FnMut(T) -> Result<()>,
) -> Result<()> {
    let total = writes as u64 * len;
    let started = (writes > 1).then(&mut now);
    let mut copied = 0;
    let mut previous = None;
    let result = offsets.try_for_each(|offset| {
        if origin == CopyOrigin::Saved(offset) {
            progress.verified(len);
            return Ok(());
        }
        put(offset)?;
        // read_id already counted one block towards local throughput.
        if origin == CopyOrigin::Local && copied == 0 {
            progress.verified(len);
        } else {
            progress.advance(len);
        }
        copied += len;
        if copied < total
            && (previous.is_some()
                || started.is_some_and(|at| now().duration_since(at) >= Duration::from_secs(1)))
        {
            let mut cursor = progress.local_check.lock().unwrap();
            previous.get_or_insert(*cursor);
            *cursor = Some((LocalCheck::Reuse, copied, total));
        }
        Ok(())
    });
    if let Some(cursor) = previous {
        *progress.local_check.lock().unwrap() = cursor;
    }
    result
}

fn read_id(
    file: &mut fs::File,
    offset: u64,
    len: u32,
    buf: &mut Vec<u8>,
    progress: &Progress,
) -> Result<ChunkId> {
    progress.check()?;
    buf.resize(len as usize, 0);
    file.seek(SeekFrom::Start(offset))
        .and_then(|_| file.read_exact(buf))
        .map_err(|_| DISK_ERROR)?;
    progress
        .processed
        .fetch_add(u64::from(len), Ordering::Relaxed);
    Ok((len, Sha1::digest(buf).into()))
}

// Steam or another launcher may have updated the live file after DASH wrote
// its index. Only actual file contents can disqualify an equal-sized file.
pub(super) fn reuse_current<T>(
    root: &Path,
    rel: &Path,
    (size, hash): (u64, &str),
    previous: Option<&(u64, String)>,
    parts: &[Part<T>],
    payload: &mut transaction::Payload,
    progress: &Progress,
) -> Result<bool> {
    let path = checked(root, rel)?;
    // Imported files may have no DASH index. Sample them like changed
    // archives. Only a mismatch can skip the full, locked verification.
    if size >= 8 << 20 && !parts.is_empty() && previous.is_none_or(|(_, old)| old != hash) {
        if let Some(mut file) = partial_file(&path, false)? {
            if file.metadata().map_err(|_| DISK_ERROR)?.len() == size {
                let mut buf = Vec::new();
                for index in [0, parts.len() - 1, parts.len() / 2] {
                    let part = &parts[index];
                    if u64::from(part.id.0) > size / 8 {
                        continue;
                    }
                    if read_id(&mut file, part.offset, part.id.0, &mut buf, progress)? != part.id {
                        payload
                            .inventory
                            .insert(rel.to_owned(), (size, hash.to_owned()));
                        return Ok(false);
                    }
                    if parts.len() < 3 {
                        break;
                    }
                }
            }
        }
    }
    payload.examine(rel, &path, size, hash, progress)
}

pub(super) fn prior<'a>(
    root: &'a Path,
    rel: &'a Path,
    same_content: Option<&'a Path>,
    lengths: Option<&'a [u32]>,
) -> Result<Option<Prior<'a>>> {
    // Prefer a complete match by content even for an occupied path. Two
    // files can exchange names during the same update.
    if let Some(other) =
        same_content.filter(|path| !path.as_os_str().eq_ignore_ascii_case(rel.as_os_str()))
    {
        if let Some(file) = other
            .to_str()
            .and_then(|name| installed_source(root, name).ok().flatten())
        {
            return Ok(Some(Prior {
                file,
                root,
                rel: other,
                destination_lengths: lengths,
            }));
        }
    }
    let file = installed_source(root, rel.to_str().ok_or(PATH_ERROR)?).map_err(|_| DISK_ERROR)?;
    Ok(file.map(|file| Prior {
        file,
        root,
        rel,
        destination_lengths: lengths,
    }))
}

// The caller passes only checked, ordered layouts. Keep the installation
// read-only, even for swaps. Saved chunks take precedence over the old file.
pub(super) fn plan_file<T>(
    stage: &Path,
    rel: &Path,
    old: Option<Prior<'_>>,
    size: u64,
    parts: Vec<Part<T>>,
    progress: &Progress,
    requests: &mut Batch<T>,
) -> Result<()> {
    progress.check()?;
    // The full-file pass may already be at 100%. This pass covers only
    // changed targets, with no credit to verified bytes for local misses.
    let start = requests.inspected;
    let end = start.saturating_add(size);
    let total = requests.changed_bytes.max(end);
    let blocks = |offset: u64| {
        progress.check_position(LocalCheck::Blocks, start + offset.min(size), total);
    };
    let mut needed = HashMap::<ChunkId, Vec<u64>>::new();
    for part in &parts {
        needed.entry(part.id).or_default().push(part.offset);
    }
    let mut buf = Vec::new();
    let mut out = partial_file(&checked(stage, rel)?, true)?;
    if let Some(file) = &mut out {
        let saved = file.metadata().map_err(|_| DISK_ERROR)?.len();
        if saved > size {
            file.set_len(size).map_err(|_| DISK_ERROR)?;
        }
        let saved = saved.min(size);
        for part in &parts {
            let through = part.offset + u64::from(part.id.0);
            if through > saved {
                break;
            }
            if !needed.contains_key(&part.id) {
                continue;
            }
            let id = read_id(file, part.offset, part.id.0, &mut buf, progress)?;
            if old.is_some() {
                // Even a rejected sparse range is progress in the resume
                // pass. It says nothing about the old installation.
                progress.check_position(LocalCheck::Saved, through, saved);
            } else {
                blocks(through);
            }
            if id != part.id {
                continue;
            }
            if let Some(offsets) = needed.remove(&part.id) {
                copy_repeated(
                    progress,
                    offsets,
                    Some(part.offset),
                    u64::from(part.id.0),
                    Instant::now,
                    |offset| write(file, offset, &buf, progress),
                )?;
            }
        }
    } else if size == 0 {
        output(stage, rel)?;
    }

    let mut next = old;
    let mut scan_start = 0;
    while let Some(Prior {
        file: mut old,
        root,
        rel: old_rel,
        destination_lengths,
    }) = next.take().filter(|_| !needed.is_empty())
    {
        // A rename hint comes from an earlier index. Only read the file at
        // the actual destination if the hinted source could not supply it.
        let alternate = !old_rel.as_os_str().eq_ignore_ascii_case(rel.as_os_str());
        let scan_end = if alternate { size / 2 } else { size };
        let source = &mut old;
        let prior_len = match source.metadata() {
            Ok(meta) => meta.len(),
            Err(_) if alternate => 0,
            Err(_) => return Err(DISK_ERROR),
        };
        let base = Arc::new(root.to_owned());
        let old_rel = Arc::new(old_rel.to_owned());
        let mut shifted_first = false;
        let lengths = destination_lengths
            .filter(|_| !alternate)
            .filter(|sizes| sizes.iter().map(|&len| u64::from(len)).sum::<u64>() == prior_len);
        let slots = if let Some(lengths) = lengths {
            // A previous manifest can have entirely different boundaries.
            // The lengths only guide reads. Every hit must pass the new SHA-1.
            let mut offset = 0;
            let mut slots = Vec::new();
            for &len in lengths {
                if len > 0 && len <= 64 << 20 {
                    slots.push((offset, len, None));
                }
                offset += u64::from(len);
            }
            // A cached layout can be stale even with the same file length.
            // Also try new boundaries, but only for still-needed ranges
            // that were not already inspected in the old layout.
            let old_count = slots.len();
            for part in &parts {
                if slots[..old_count]
                    .binary_search_by_key(&(part.offset, part.id.0), |&(start, width, _)| {
                        (start, width)
                    })
                    .is_err()
                {
                    slots.push((part.offset, part.id.0, Some(part.id)));
                }
            }
            slots
        } else {
            // Prefer unmatched offsets, then inspect the old positions
            // underneath saved chunks too. A swap can live there on resume.
            let (mut slots, saved): (Vec<_>, Vec<_>) =
                parts.iter().partition(|part| needed.contains_key(&part.id));
            slots.extend(saved);
            slots
                .into_iter()
                .map(|p| (p.offset, p.id.0, None))
                .collect()
        };
        // Stale layouts may add fallback positions. Weight the current
        // file once, even when both sets of boundaries must be examined.
        let span = slots
            .iter()
            .map(|&(_, width, _)| u64::from(width))
            .sum::<u64>();
        let mut cursor = 0u64;
        blocks(scan_start);
        let mut misses = 0usize;
        let count = slots.len();
        let try_shift = lengths.is_none() && prior_len != size;
        let mut inspected = HashSet::new();
        'slots: for (index, (start, width, fallback)) in slots.into_iter().enumerate() {
            progress.check()?;
            if needed.is_empty() {
                break;
            }
            cursor += u64::from(width);
            let position = scan_start
                + (u128::from(cursor) * u128::from(scan_end - scan_start)
                    / u128::from(span.max(1))) as u64;
            if fallback.is_some_and(|id| !needed.contains_key(&id)) {
                blocks(position);
                continue;
            }
            // A block can move within an archive. Look up what we actually
            // read by hash. Also try the distance from EOF after insertions
            // or deletions, preferring the alignment that matched last.
            let len = u64::from(width);
            let direct = Some(start).filter(|offset| *offset + len <= prior_len);
            // Don't scan an entirely repacked archive twice. After a run of
            // misses, sample for a shifted suffix every few blocks. Direct
            // matches remain eligible at every offset.
            let shifted = size
                .checked_sub(start)
                .and_then(|remaining| prior_len.checked_sub(remaining))
                .filter(|_| try_shift && (misses < 4 || misses % 16 == 0 || count - index <= 16));
            let mut candidates = [direct, shifted];
            if shifted_first {
                candidates.reverse();
            }
            misses += 1;
            for offset in candidates.into_iter().flatten() {
                // Inserting or removing whole chunks can align an EOF probe
                // with a direct probe. Each read already satisfies every
                // destination with that hash, even after a resumed swap.
                if try_shift && !inspected.insert((offset, width)) {
                    continue;
                }
                let id = match read_id(source, offset, width, &mut buf, progress) {
                    Ok(id) => id,
                    Err(DISK_ERROR) if alternate => break 'slots,
                    Err(error) => return Err(error),
                };
                // This old block may now belong to a different file.
                // Batch::missing reopens it and verifies its SHA-1 again.
                requests.local.entry(id).or_insert_with(|| Local {
                    base: base.clone(),
                    rel: old_rel.clone(),
                    offset,
                });
                let Some(destinations) = needed.remove(&id) else {
                    continue;
                };
                shifted_first = Some(offset) == shifted;
                misses = 0;
                let file = match &mut out {
                    Some(file) => file,
                    None => out.insert(output(stage, rel)?),
                };
                copy_repeated(progress, destinations, None, len, Instant::now, |dest| {
                    write(file, dest, &buf, progress)
                })?;
                break;
            }
            blocks(position);
        }
        if alternate && !needed.is_empty() {
            scan_start = scan_end;
            next = prior(root, rel, None, destination_lengths)?;
        }
    }
    blocks(size);
    requests.inspected = end;
    requests.verified(
        stage,
        rel,
        parts.iter().filter(|part| !needed.contains_key(&part.id)),
    );
    if !needed.is_empty() {
        let rel = Arc::new(rel.to_owned());
        for part in parts {
            // Group offsets once, but a later occurrence in the same file
            // may be the only one with a known compressed size.
            let dest = needed.remove(&part.id).map(|offsets| Destination {
                rel: rel.clone(),
                offsets,
            });
            requests.request(part, dest);
        }
    }
    Ok(())
}

pub(super) async fn transfer<T, F>(
    stage: &Path,
    requests: Batch<T>,
    progress: &Progress,
    fetch: impl Fn(T) -> F,
) -> Result<()>
where
    F: Future<Output = Result<Vec<u8>>>,
{
    progress.check()?;
    let requests = requests.missing(stage, progress)?;
    *progress.local_check.lock().unwrap() = None;
    // Missing cb_compressed means unknown. Never substitute installed bytes.
    let budget = requests.iter().try_fold(0u64, |total, request| {
        (request.compressed != 0).then_some(())?;
        total.checked_add(u64::from(request.compressed))
    });
    if let Some(bytes) = budget {
        progress.set_download_bytes(bytes);
    }
    if requests.is_empty() {
        return Ok(());
    }
    progress.begin_depot();
    let result = fetch_missing(stage, requests, progress, fetch).await;
    progress.fetching.store(false, Ordering::Release);
    progress.check()?;
    result
}

async fn fetch_missing<T, F>(
    stage: &Path,
    requests: Vec<Request<T>>,
    progress: &Progress,
    fetch: impl Fn(T) -> F,
) -> Result<()>
where
    F: Future<Output = Result<Vec<u8>>>,
{
    // Keep the normal request window for Steam's small chunks, but don't
    // allow 64 unusually large chunks to queue gigabytes of decoded data.
    const WINDOW: usize = 64 << 20;
    let largest = requests
        .iter()
        .map(|r| r.id.0.max(r.compressed))
        .max()
        .unwrap_or(1);
    let count = progress
        .limit
        .streams(steam_cdn::download_concurrency())
        .min((WINDOW / largest.max(1) as usize).max(1));
    let fetch = &fetch;
    let pending = stream::iter(requests)
        .map(|request| async move {
            progress.check()?;
            let bytes = fetch(request.fetch).await?;
            if bytes.len() != request.id.0 as usize {
                return Err(INCOMPLETE_PAYLOAD);
            }
            Ok((request.destinations, request.compressed, bytes))
        })
        .buffer_unordered(count);
    let mut pending = std::pin::pin!(pending);
    let mut current: Option<(Arc<PathBuf>, fs::File)> = None;
    while let Some(response) = pending.next().await {
        progress.check()?;
        let (destinations, compressed, data) = response?;
        write_copies(
            stage,
            &mut current,
            &destinations,
            &data,
            Some(compressed),
            progress,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod patch_tests {
    use super::*;
    use crate::install::tests::progress;

    #[test]
    fn steam_delta_patch_stale_rename_uses_both_files_before_download() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let rel = Path::new("a");
        let renamed = Path::new("b");
        for (alternate, download, reads) in [
            (b"".as_slice(), 3, 8),
            (b"xx", 3, 8),
            (b"xxxxYYYY", 3, 16),
            (b"xxxxBBBB", 0, 12),
            (b"AAAABBBB", 0, 8),
        ] {
            let game = tempfile::tempdir().unwrap();
            let stage = tempfile::tempdir().unwrap();
            fs::write(game.path().join(rel), b"AAAAxxxx").unwrap();
            fs::write(game.path().join(renamed), alternate).unwrap();
            let parts = [b"AAAA", b"BBBB"]
                .into_iter()
                .enumerate()
                .map(|(i, data)| Part {
                    id: (4, Sha1::digest(data).into()),
                    offset: i as u64 * 4,
                    compressed: 3,
                    fetch: data,
                })
                .collect();
            let p = progress();
            let mut batch = Batch::default();
            let source = prior(game.path(), rel, Some(renamed), None).unwrap();
            plan_file(stage.path(), rel, source, 8, parts, &p, &mut batch).unwrap();
            assert_eq!(p.processed.load(Ordering::Relaxed), reads);
            rt.block_on(transfer(stage.path(), batch, &p, |block| {
                assert_eq!(block, b"BBBB");
                std::future::ready(Ok(block.to_vec()))
            }))
            .unwrap();
            assert_eq!(p.payload(), Some((download, download)));
            assert_eq!(p.done.load(Ordering::Relaxed), 8);
            assert_eq!(fs::read(stage.path().join(rel)).unwrap(), b"AAAABBBB");
            assert_eq!(fs::read(game.path().join(rel)).unwrap(), b"AAAAxxxx");
            assert_eq!(fs::read(game.path().join(renamed)).unwrap(), alternate);
        }
    }

    #[test]
    fn steam_delta_patch_network_credit_survives_write_failure_but_resume_rechecks_files() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let stage = tempfile::tempdir().unwrap();
        let root = stage.path();
        let plan = |p: &Progress| {
            let mut batch = Batch::default();
            for name in ["first", "second"] {
                let part = Part {
                    id: (4, Sha1::digest(b"DATA").into()),
                    offset: 0,
                    compressed: 3,
                    fetch: (),
                };
                plan_file(root, Path::new(name), None, 4, vec![part], p, &mut batch).unwrap();
            }
            batch
        };
        let p = progress();
        let batch = plan(&p);
        assert_eq!(batch.pending.len(), 1);
        // A directory appears in place of the second output after planning.
        fs::create_dir(root.join("second")).unwrap();
        let result = rt.block_on(transfer(root, batch, &p, |_| {
            assert_eq!(p.payload(), Some((0, 3)));
            std::future::ready(Ok(b"DATA".to_vec()))
        }));
        assert!(result.is_err());
        assert_eq!(p.payload(), Some((3, 3)));
        assert_eq!(p.downloaded.load(Ordering::Relaxed), 3);
        assert_eq!(p.done.load(Ordering::Relaxed), 4);
        assert_eq!(p.processed.load(Ordering::Relaxed), 4);
        assert_eq!(fs::read(root.join("first")).unwrap(), b"DATA");
        assert!(!p.fetching.load(Ordering::Acquire));
        assert!(p.local_check.lock().unwrap().is_none());
        assert!(p.apply_plan.get().is_none());

        fs::remove_dir(root.join("second")).unwrap();
        fs::write(root.join("first"), b"BAD!").unwrap();
        let next = progress();
        let batch = plan(&next);
        assert_eq!(next.done.load(Ordering::Relaxed), 0);
        rt.block_on(transfer(root, batch, &next, |_| {
            assert_eq!(next.payload(), Some((0, 3)));
            std::future::ready(Ok(b"DATA".to_vec()))
        }))
        .unwrap();
        assert_eq!(next.downloaded.load(Ordering::Relaxed), 3);
        assert_eq!(next.done.load(Ordering::Relaxed), 8);
        for name in ["first", "second"] {
            assert_eq!(fs::read(root.join(name)).unwrap(), b"DATA");
        }
    }

    #[test]
    fn steam_delta_patch_slow_network_copies_show_writes_and_clear_cursor_on_pause() {
        let p = progress();
        p.set_download_bytes(3);
        p.downloaded(3);
        let clock = std::cell::Cell::new(Instant::now());
        let result = copy_series(
            &p,
            0..1024,
            1024,
            CopyOrigin::Downloaded,
            4,
            || clock.get(),
            |i| {
                if i == 2 {
                    assert_eq!(
                        *p.local_check.lock().unwrap(),
                        Some((LocalCheck::Reuse, 8, 4096))
                    );
                    p.stop.store(true, Ordering::Release);
                }
                clock.set(clock.get() + Duration::from_secs(2));
                p.check()
            },
        );
        assert_eq!(result, Err(STOP));
        assert_eq!(p.done.load(Ordering::Relaxed), 8);
        assert_eq!(p.processed.load(Ordering::Relaxed), 8);
        assert_eq!(p.downloaded.load(Ordering::Relaxed), 3);
        assert!(p.local_check.lock().unwrap().is_none());
        assert!(p.apply_plan.get().is_none());
    }

    #[test]
    fn steam_delta_patch_unindexed_archive_probes_only_reject_never_accept() {
        let game = tempfile::tempdir().unwrap();
        let rel = Path::new("archive");
        let block = vec![3u8; 1 << 20];
        let original = block.repeat(8);
        let size = original.len() as u64;
        let hash = format!("{:x}", Sha1::digest(&original));
        let id = (block.len() as u32, Sha1::digest(&block).into());
        let parts: Vec<_> = (0..8)
            .map(|index| Part {
                id,
                offset: index * block.len() as u64,
                compressed: 123,
                fetch: (),
            })
            .collect();
        // A mismatch at the end needs only two reads. Damage outside all
        // three probes is detected by the same full hash as a healthy file.
        for (damage, reads) in [(Some(7), 2), (Some(2), 11), (None, 11)] {
            let mut data = original.clone();
            if let Some(index) = damage {
                data[index * block.len()] ^= 1;
            }
            fs::write(game.path().join(rel), data).unwrap();
            let p = progress();
            let mut payload = transaction::Payload::default();
            let reused = reuse_current(
                game.path(),
                rel,
                (size, &hash),
                None,
                &parts,
                &mut payload,
                &p,
            )
            .unwrap();
            assert_eq!(reused, damage.is_none());
            assert_eq!(
                p.processed.load(Ordering::Relaxed),
                reads * block.len() as u64
            );
            assert_eq!(payload.inventory.get(rel), Some(&(size, hash.clone())));
            assert_eq!(
                payload.lock_reused(game.path(), &p).unwrap().len(),
                usize::from(reused)
            );
            assert_eq!(p.done.load(Ordering::Relaxed), 0);
            assert_eq!(p.payload(), None);
        }
    }
}
