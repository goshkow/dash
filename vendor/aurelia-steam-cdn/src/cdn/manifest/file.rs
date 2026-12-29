// Modified by Aurelia; see README.
use futures::{Stream, StreamExt};
use itertools::Itertools;
use sha1::Digest;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{fmt::Write, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::Semaphore,
};
use tracing;

use crate::{Error, cdn::inner::InnerClient};

/// Steam EDepotFileFlag::Executable bit.
#[cfg(unix)]
pub const FLAG_EXECUTABLE: u32 = 32;

/// Steam EDepotFileFlag::Directory bit.
pub const FLAG_DIRECTORY: u32 = 64;

/// Steam EDepotFileFlag::Symlink bit.
pub const FLAG_SYMLINK: u32 = 512;

/// First bytes of executables a depot may ship without `FLAG_EXECUTABLE`.
#[cfg(unix)]
const EXECUTABLE_MAGIC: &[&[u8]] = &[
    b"\x7fELF",
    b"#!",
    b"\xcf\xfa\xed\xfe", // Mach-O, 64-bit
    b"\xce\xfa\xed\xfe", // Mach-O, 32-bit
    b"\xca\xfe\xba\xbe", // universal Mach-O, and harmlessly Java class files
    b"\xca\xfe\xba\xbf", // universal Mach-O, 64-bit offsets
];

/// Whether a file starting with `head` is an executable.
#[cfg(unix)]
fn looks_executable(head: &[u8]) -> bool {
    EXECUTABLE_MAGIC.iter().any(|magic| head.starts_with(magic))
}

/// Largest file `download_to_memory` accepts.
pub const MAX_IN_MEMORY_LEN: u64 = 64 << 20;

/// Refuse manifest sizes too big for memory.
fn check_in_memory_len(size: u64) -> Result<(), Error> {
    if size > MAX_IN_MEMORY_LEN {
        return Err(Error::Unexpected(format!(
            "file of {size} bytes is too large to read into memory"
        )));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ChunkData {
    pub(super) sha: Vec<u8>,
    pub(super) crc: u32,
    pub(super) offset: u64,
    pub(super) original_size: u32,
    pub(super) compressed_size: u32,
}

// Validate the full layout before the first set_len/write. Missing data must
// not be silently filled with old bytes from a resumed download.
fn checked_chunks(chunks: &[ChunkData], size: u64) -> Result<Vec<&ChunkData>, Error> {
    let chunks: Vec<_> = chunks.iter().sorted_by_key(|c| c.offset).collect();
    let mut end = 0u64;
    for chunk in &chunks {
        let n = chunk.original_size;
        if chunk.offset != end
            || n == 0
            || n as usize > crate::utils::lzma::MAX_CHUNK_LEN
            || chunk.sha.len() != 20
            || size > i64::MAX as u64
            || u64::from(n) > size.saturating_sub(end)
        {
            return Err(Error::Unexpected("invalid file chunk range".into()));
        }
        end += u64::from(n);
    }
    if end != size {
        return Err(Error::Unexpected("incomplete file chunk layout".into()));
    }
    Ok(chunks)
}

impl ChunkData {
    pub fn sha(&self) -> Vec<u8> {
        self.sha.clone()
    }

    pub fn id(&self) -> String {
        self.sha.iter().fold(String::new(), |mut output, b| {
            let _ = write!(output, "{b:02x}");
            output
        })
    }

    pub fn crc(&self) -> u32 {
        self.crc
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn original_size(&self) -> u32 {
        self.original_size
    }

    pub fn compressed_size(&self) -> u32 {
        self.compressed_size
    }
}

#[derive(Debug, Clone)]
pub struct ManifestFile {
    pub(super) inner: Arc<InnerClient>,
    pub(super) app_id: u32,
    pub(super) depot_id: u32,
    pub(super) filename: String,
    pub(super) size: u64,
    pub(super) flags: u32,
    pub(super) sha_filename: Vec<u8>,
    pub(super) sha_content: Vec<u8>,
    pub(super) chunks: Vec<ChunkData>,
    pub(super) linktarget: String,
}

impl ManifestFile {
    pub fn full_path(&self) -> String {
        self.filename
            .trim_matches(|c: char| c.is_whitespace() || c == '\0')
            .replace("\\", "/")
    }

    pub fn path(&self) -> String {
        let full_path = self.full_path();
        if let Some(pos) = full_path.rfind('/') {
            full_path[..pos].to_string()
        } else {
            full_path
        }
    }

    pub fn filename(&self) -> String {
        self.full_path()
            .rsplit("/")
            .next()
            .unwrap_or("")
            .to_string()
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn flags(&self) -> u32 {
        self.flags
    }

    pub fn sha_filename(&self) -> Vec<u8> {
        self.sha_filename.clone()
    }

    pub fn sha_content(&self) -> Vec<u8> {
        self.sha_content.clone()
    }

    pub fn chunks(&self) -> &Vec<ChunkData> {
        self.chunks.as_ref()
    }

    /// Validate the complete file layout before a caller stages any ranges.
    pub fn checked_chunks(&self) -> Result<Vec<&ChunkData>, Error> {
        checked_chunks(self.chunks(), self.size)
    }

    /// Fetch one missing range with the same retries, rate limit, length and
    /// digest checks used by a full depot download.
    pub async fn download_chunk(
        &self,
        depot_key: [u8; 32],
        chunk: &ChunkData,
    ) -> Result<Vec<u8>, Error> {
        self.inner
            .get_chunk(
                self.app_id,
                self.depot_id,
                depot_key,
                chunk.id(),
                &chunk.sha,
                chunk.original_size,
            )
            .await
    }

    pub fn linktarget(&self) -> String {
        self.linktarget.clone()
    }

    /// Fetch this file's full content into memory. Symlink entries store
    /// their link target as chunk data, so they need content without a
    /// destination file on disk.
    ///
    /// Refuses files over [`MAX_IN_MEMORY_LEN`].
    pub async fn download_to_memory(&self, depot_key: [u8; 32]) -> Result<Vec<u8>, Error> {
        check_in_memory_len(self.size)?;
        let mut buffer = vec![0u8; self.size as usize];
        for chunk in self
            .chunks()
            .iter()
            .sorted_by(|a, b| a.offset.cmp(&b.offset))
        {
            let data = self.download_chunk(depot_key, chunk).await?;
            let offset = chunk.offset as usize;
            let end = offset.saturating_add(data.len()).min(buffer.len());
            if offset < end {
                buffer[offset..end].copy_from_slice(&data[..end - offset]);
            }
        }
        Ok(buffer)
    }

    /// Download into `target_path`, reusing matching chunks.
    ///
    /// `on_progress(bytes, reused)` fires per chunk.
    pub async fn download(
        &self,
        depot_key: [u8; 32],
        target_path: &std::path::Path,
        verify_mode: bool,
        abort_signal: Option<Arc<AtomicBool>>,
        limit: Option<Arc<Semaphore>>,
        on_progress: Option<ProgressFn>,
    ) -> Result<(), Error> {
        self.download_seeded(
            depot_key,
            target_path,
            verify_mode,
            abort_signal,
            limit,
            on_progress,
            None,
        )
        .await
    }

    pub(crate) async fn download_seeded(
        &self,
        depot_key: [u8; 32],
        target_path: &std::path::Path,
        verify_mode: bool,
        abort_signal: Option<Arc<AtomicBool>>,
        limit: Option<Arc<Semaphore>>,
        on_progress: Option<ProgressFn>,
        source: Option<std::fs::File>,
    ) -> Result<(), Error> {
        let semaphore = limit.unwrap_or_else(|| Arc::new(Semaphore::new(4)));
        let source =
            source.map(|file| Arc::new(tokio::sync::Mutex::new(tokio::fs::File::from_std(file))));

        let chunks = self.checked_chunks()?;
        let metadata_before = tokio::fs::metadata(target_path).await;
        let file_exists_before = metadata_before.is_ok();
        let current_len_before = metadata_before.as_ref().map(|m| m.len()).unwrap_or(0);

        // Opened only when a chunk changes.
        let mut opener = FileOpener {
            path: target_path,
            #[cfg(unix)]
            metadata: metadata_before.as_ref().ok(),
            #[cfg(unix)]
            read_only: None,
        };

        // New or resized files: write now.
        let mut out = None;
        if !file_exists_before || current_len_before != self.size {
            let file = opener.open().await?;
            file.set_len(self.size).await.map_err(Error::Io)?;
            out = Some(file);
        }

        let disk = self.inner.disk_checks();
        let tasks = chunks.into_iter().map(|chunk_data| {
            let job = ChunkJob {
                inner: self.inner.clone(),
                app_id: self.app_id,
                depot_id: self.depot_id,
                depot_key,
                id: chunk_data.id(),
                sha: chunk_data.sha.clone(),
                offset: chunk_data.offset,
                size: chunk_data.original_size,
                target_path: target_path.to_path_buf(),
                // Only existing files hold chunks.
                check_disk: file_exists_before,
                source: source.clone(),
                verify_mode,
            };
            AbortOnDrop(tokio::spawn(job.run(
                semaphore.clone(),
                disk.clone(),
                abort_signal.clone(),
                on_progress.clone(),
            )))
        });
        // A large archive may have tens of thousands of chunks. Only start
        // a bounded window. Keep permits until the writer consumes each body.
        let results = futures::stream::iter(tasks)
            .buffer_unordered(super::super::download_concurrency())
            .map(|joined| joined.map_err(Error::from).and_then(|r| r));
        write_chunks(&mut out, &mut opener, results, abort_signal.as_deref()).await?;
        drop(out);
        // Restores a read-only mode.
        #[cfg(unix)]
        drop(opener);
        #[cfg(unix)]
        self.apply_unix_mode(target_path).await?;

        Ok(())
    }

    #[cfg(unix)]
    pub(crate) async fn apply_unix_mode(&self, target_path: &std::path::Path) -> Result<(), Error> {
        use std::os::unix::fs::PermissionsExt;

        if self.flags & FLAG_EXECUTABLE == 0 {
            // Flagless depots: detect executables by their first bytes.
            let mut head = [0u8; 4];
            let read = match tokio::fs::File::open(target_path).await {
                Ok(mut f) => f.read(&mut head).await.unwrap_or(0),
                Err(_) => 0,
            };
            if !looks_executable(&head[..read]) {
                return Ok(());
            }
        }
        let metadata = tokio::fs::metadata(target_path).await.map_err(Error::Io)?;
        let mut permissions = metadata.permissions();
        if permissions.mode() & 0o111 != 0 {
            return Ok(());
        }
        permissions.set_mode(permissions.mode() | 0o755);
        tokio::fs::set_permissions(target_path, permissions)
            .await
            .map_err(Error::Io)?;
        Ok(())
    }
}

/// Restores a read-only file's permissions when dropped.
#[cfg(unix)]
struct ReadOnly<'a>(&'a std::path::Path, std::fs::Permissions);

#[cfg(unix)]
impl Drop for ReadOnly<'_> {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(self.0, self.1.clone());
    }
}

/// Add owner write to a read-only file until the guard drops.
#[cfg(unix)]
async fn make_owner_writable<'a>(
    path: &'a std::path::Path,
    metadata: &std::fs::Metadata,
) -> Result<Option<ReadOnly<'a>>, Error> {
    use std::os::unix::fs::PermissionsExt;

    let mode = metadata.permissions().mode();
    if mode & 0o200 != 0 {
        return Ok(None);
    }
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode | 0o200))
        .await
        .map_err(Error::Io)?;
    Ok(Some(ReadOnly(path, metadata.permissions())))
}

/// Opens a chunk target for writing.
trait OpenWriter {
    type Writer: AsyncWriteExt + AsyncSeekExt + Unpin;

    fn open(&mut self) -> impl Future<Output = Result<Self::Writer, Error>> + Send;
}

/// Target file, made writable on open.
struct FileOpener<'a> {
    path: &'a std::path::Path,
    /// `None` when the file is new.
    #[cfg(unix)]
    metadata: Option<&'a std::fs::Metadata>,
    #[cfg(unix)]
    read_only: Option<ReadOnly<'a>>,
}

impl OpenWriter for FileOpener<'_> {
    type Writer = tokio::fs::File;

    async fn open(&mut self) -> Result<tokio::fs::File, Error> {
        #[cfg(unix)]
        if let Some(metadata) = self.metadata
            && self.read_only.is_none()
        {
            self.read_only = make_owner_writable(self.path, metadata).await?;
        }
        tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .open(self.path)
            .await
            .map_err(Error::Io)
    }
}

/// `(bytes, reused_from_disk)` progress callback.
pub type ProgressFn = Arc<dyn Fn(u64, bool) + Send + Sync + 'static>;

/// Spawned task, aborted when dropped.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl<T> std::future::Future for AbortOnDrop<T> {
    type Output = Result<T, tokio::task::JoinError>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        std::pin::Pin::new(&mut self.0).poll(cx)
    }
}

type Seed = Arc<tokio::sync::Mutex<tokio::fs::File>>;

struct PendingWrite {
    data: Vec<u8>,
    local: bool,
    on_progress: Option<ProgressFn>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

/// One chunk: reuse or fetch.
struct ChunkJob {
    inner: Arc<InnerClient>,
    app_id: u32,
    depot_id: u32,
    depot_key: [u8; 32],
    id: String,
    sha: Vec<u8>,
    offset: u64,
    size: u32,
    target_path: std::path::PathBuf,
    check_disk: bool,
    source: Option<Seed>,
    /// Mismatches are only news when verifying.
    verify_mode: bool,
}

impl ChunkJob {
    /// `(offset, None)` when reused or aborted.
    async fn run(
        self,
        semaphore: Arc<Semaphore>,
        disk: Arc<Semaphore>,
        abort_signal: Option<Arc<AtomicBool>>,
        on_progress: Option<ProgressFn>,
    ) -> Result<(u64, Option<PendingWrite>), Error> {
        let aborted = || {
            abort_signal
                .as_ref()
                .is_some_and(|s| s.load(Ordering::Relaxed))
        };
        if aborted() {
            return Ok((self.offset, None));
        }
        // Disk checks don't hold back downloads.
        if self.check_disk || self.source.is_some() {
            let permit = disk.acquire_owned().await?;
            if aborted() {
                return Ok((self.offset, None));
            }
            if self.check_disk && self.on_disk().await? {
                tracing::debug!("Verified chunk {}", self.id);
                if let Some(cb) = &on_progress {
                    cb(self.size as u64, true);
                }
                return Ok((self.offset, None));
            }
            if let Some(source) = &self.source {
                let mut file = source.lock().await;
                if aborted() {
                    return Ok((self.offset, None));
                }
                if let Some(data) =
                    matching_extent(&mut file, self.offset, self.size, &self.sha).await
                {
                    return Ok((
                        self.offset,
                        Some(PendingWrite {
                            data,
                            local: true,
                            on_progress,
                            _permit: permit,
                        }),
                    ));
                }
            }
        }
        let permit = semaphore.acquire_owned().await?;
        if aborted() {
            return Ok((self.offset, None));
        }
        let data = self
            .inner
            .get_chunk(
                self.app_id,
                self.depot_id,
                self.depot_key,
                self.id.clone(),
                &self.sha,
                self.size,
            )
            .await?;
        Ok((
            self.offset,
            Some(PendingWrite {
                data,
                local: false,
                on_progress,
                _permit: permit,
            }),
        ))
    }

    /// Whether the bytes on disk match.
    async fn on_disk(&self) -> Result<bool, Error> {
        match disk_chunk(&self.target_path, self.offset, self.size, &self.sha).await? {
            DiskChunk::Matches => Ok(true),
            DiskChunk::Missing => Ok(false),
            DiskChunk::Differs => {
                if mismatch_is_corruption(self.verify_mode) {
                    tracing::warn!("Corruption detected in chunk {}", self.id);
                } else {
                    tracing::debug!("Chunk {} not on disk yet", self.id);
                }
                Ok(false)
            }
        }
    }
}

/// What the file holds at a chunk's range.
#[derive(Debug, PartialEq, Eq)]
enum DiskChunk {
    /// File too short or unreadable.
    Missing,
    Matches,
    Differs,
}

/// Fresh or partial writes differ normally.
fn mismatch_is_corruption(verify_mode: bool) -> bool {
    verify_mode
}

/// Read only bounded manifest ranges. A missing or mismatched range
/// falls back to the normal Steam download, never to unverified bytes.
async fn matching_extent(
    file: &mut tokio::fs::File,
    offset: u64,
    size: u32,
    sha: &[u8],
) -> Option<Vec<u8>> {
    if size == 0
        || size as usize > crate::utils::lzma::MAX_CHUNK_LEN
        || sha.len() != 20
        || offset.checked_add(u64::from(size))? > i64::MAX as u64
    {
        return None;
    }
    file.seek(tokio::io::SeekFrom::Start(offset)).await.ok()?;
    let mut buffer = vec![0u8; size as usize];
    file.read_exact(&mut buffer).await.ok()?;
    (sha1::Sha1::digest(&buffer).as_slice() == sha).then_some(buffer)
}

async fn disk_chunk(
    path: &std::path::Path,
    offset: u64,
    size: u32,
    sha: &[u8],
) -> Result<DiskChunk, Error> {
    let Ok(mut file) = tokio::fs::File::open(path).await else {
        return Ok(DiskChunk::Missing);
    };
    let len = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    // Oversized chunks: refetch, then reject.
    if size as usize > crate::utils::lzma::MAX_CHUNK_LEN {
        return Ok(DiskChunk::Missing);
    }
    if offset
        .checked_add(u64::from(size))
        .is_none_or(|end| len < end)
    {
        return Ok(DiskChunk::Missing);
    }
    file.seek(tokio::io::SeekFrom::Start(offset))
        .await
        .map_err(Error::Io)?;
    let mut buffer = vec![0u8; size as usize];
    if file.read_exact(&mut buffer).await.is_err() {
        return Ok(DiskChunk::Missing);
    }
    Ok(if sha1::Sha1::digest(&buffer).as_slice() == sha {
        DiskChunk::Matches
    } else {
        DiskChunk::Differs
    })
}

/// Write `(offset, data)` results in arrival order.
///
/// `None` data means the chunk was already on disk.
/// Empty `out` opens on first write.
async fn write_chunks<O, S>(
    out: &mut Option<O::Writer>,
    opener: &mut O,
    results: S,
    abort_signal: Option<&AtomicBool>,
) -> Result<(), Error>
where
    O: OpenWriter,
    S: Stream<Item = Result<(u64, Option<PendingWrite>), Error>>,
{
    let mut results = std::pin::pin!(results);
    while let Some(result) = results.next().await {
        if abort_signal.is_some_and(|s| s.load(Ordering::Relaxed)) {
            break;
        }
        let (offset, data) = result?;
        if let Some(chunk) = data {
            let file = match out {
                Some(file) => file,
                None => out.insert(opener.open().await?),
            };
            file.seek(tokio::io::SeekFrom::Start(offset))
                .await
                .map_err(Error::Io)?;
            file.write_all(&chunk.data).await.map_err(Error::Io)?;
            if let Some(cb) = chunk.on_progress {
                // Tokio file writes may still report a deferred IO error.
                file.flush().await.map_err(Error::Io)?;
                cb(chunk.data.len() as u64, chunk.local);
            }
        }
    }
    match out {
        Some(file) => file.flush().await.map_err(Error::Io),
        None => Ok(()),
    }
}

#[cfg(test)]
mod in_memory_tests {
    use super::*;

    #[test]
    fn in_memory_len_is_capped() {
        assert!(check_in_memory_len(0).is_ok());
        assert!(check_in_memory_len(MAX_IN_MEMORY_LEN).is_ok());
        assert!(check_in_memory_len(MAX_IN_MEMORY_LEN + 1).is_err());
        assert!(check_in_memory_len(u64::MAX).is_err());
    }
}

#[cfg(all(test, unix))]
mod executable_tests {
    use super::*;

    #[test]
    fn elf_and_scripts_look_executable() {
        assert!(looks_executable(b"\x7fELF"));
        assert!(looks_executable(b"#!/b"));
    }

    #[test]
    fn mach_o_binaries_look_executable() {
        for head in [
            b"\xcf\xfa\xed\xfe",
            b"\xce\xfa\xed\xfe",
            b"\xca\xfe\xba\xbe",
            b"\xca\xfe\xba\xbf",
        ] {
            assert!(looks_executable(head), "{head:x?}");
        }
    }

    #[test]
    fn data_files_do_not_look_executable() {
        for head in [&b""[..], b"#", b"\x7fEL", b"PK\x03\x04", b"\x89PNG"] {
            assert!(!looks_executable(head), "{head:x?}");
        }
    }
}

#[cfg(test)]
mod write_tests {
    use super::*;

    fn chunk(offset: u64, byte: u8, len: usize) -> Result<(u64, Option<PendingWrite>), Error> {
        Ok((
            offset,
            Some(PendingWrite {
                data: vec![byte; len],
                local: false,
                on_progress: None,
                _permit: Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap(),
            }),
        ))
    }

    /// Counts opens of a 12-byte buffer.
    #[derive(Default)]
    struct Opens(usize);

    impl OpenWriter for Opens {
        type Writer = std::io::Cursor<Vec<u8>>;

        async fn open(&mut self) -> Result<Self::Writer, Error> {
            self.0 += 1;
            Ok(std::io::Cursor::new(vec![0u8; 12]))
        }
    }

    #[tokio::test]
    async fn a_deferred_write_error_never_credits_the_last_chunk() {
        // The small write fits the buffer. Its underlying fixed-size destination
        // is shorter, so it only fails when the writer is flushed.
        struct ShortFile;
        impl OpenWriter for ShortFile {
            type Writer = tokio::io::BufWriter<std::io::Cursor<Box<[u8]>>>;
            async fn open(&mut self) -> Result<Self::Writer, Error> {
                Ok(tokio::io::BufWriter::new(std::io::Cursor::new(
                    vec![0u8; 2].into_boxed_slice(),
                )))
            }
        }
        let mut part = chunk(0, b'x', 4).unwrap();
        part.1.as_mut().unwrap().on_progress =
            Some(Arc::new(|_, _| panic!("counted unwritten bytes")));
        let results = futures::stream::iter(vec![Ok(part)]);
        let result = write_chunks(&mut None, &mut ShortFile, results, None).await;
        assert!(matches!(result, Err(Error::Io(_))));
    }

    #[tokio::test]
    async fn out_of_order_chunks_land_at_their_offsets() {
        let mut out = Some(std::io::Cursor::new(vec![0u8; 12]));
        let results = futures::stream::iter(vec![
            chunk(8, b'c', 4),
            Ok((4, None)), // already on disk
            chunk(0, b'a', 4),
        ]);
        write_chunks(&mut out, &mut Opens::default(), results, None)
            .await
            .unwrap();
        assert_eq!(out.unwrap().into_inner(), b"aaaa\0\0\0\0cccc".to_vec());
    }

    #[tokio::test]
    async fn abort_stops_before_the_next_write() {
        let mut out = Some(std::io::Cursor::new(vec![0u8; 4]));
        let abort = AtomicBool::new(true);
        let results = futures::stream::iter(vec![chunk(0, b'a', 4)]);
        write_chunks(&mut out, &mut Opens::default(), results, Some(&abort))
            .await
            .unwrap();
        assert_eq!(out.unwrap().into_inner(), vec![0u8; 4]);
    }

    #[tokio::test]
    async fn a_failed_chunk_is_reported() {
        let mut out = Some(std::io::Cursor::new(vec![0u8; 4]));
        let results = futures::stream::iter(vec![Err(Error::Unexpected("boom".into()))]);
        assert!(
            write_chunks(&mut out, &mut Opens::default(), results, None)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn chunks_all_on_disk_never_open() {
        let mut opens = Opens::default();
        let mut out = None;
        let results = futures::stream::iter(vec![Ok((0, None)), Ok((4, None))]);
        write_chunks(&mut out, &mut opens, results, None)
            .await
            .unwrap();
        assert_eq!(opens.0, 0);
        assert!(out.is_none());
    }

    #[tokio::test]
    async fn first_changed_chunk_opens_once() {
        let mut opens = Opens::default();
        let mut out = None;
        let results =
            futures::stream::iter(vec![Ok((0, None)), chunk(4, b'b', 4), chunk(8, b'c', 4)]);
        write_chunks(&mut out, &mut opens, results, None)
            .await
            .unwrap();
        assert_eq!(opens.0, 1);
        assert_eq!(out.unwrap().into_inner(), b"\0\0\0\0bbbbcccc".to_vec());
    }
}

#[cfg(test)]
mod disk_chunk_tests {
    use super::*;

    fn sha(data: &[u8]) -> Vec<u8> {
        sha1::Sha1::digest(data).to_vec()
    }

    #[test]
    fn layout_is_complete_and_bounded_before_writing() {
        let c = |offset, original_size| ChunkData {
            offset,
            original_size,
            sha: sha(b"data"),
            crc: 0,
            compressed_size: 4,
        };
        assert_eq!(checked_chunks(&[c(4, 4), c(0, 4)], 8).unwrap()[0].offset, 0);
        assert!(checked_chunks(&[], 0).is_ok());
        assert!(checked_chunks(&[c(0, 4), c(3, 5)], 8).is_err());
        assert!(checked_chunks(&[c(0, 4), c(5, 3)], 8).is_err());
        assert!(checked_chunks(&[c(0, 4)], 5).is_err());
        assert!(checked_chunks(&[c(0, 4)], 3).is_err());
        assert!(checked_chunks(&[c(u64::MAX, 1)], 0).is_err());
        assert!(checked_chunks(&[c(0, u32::MAX)], u32::MAX as u64).is_err());
    }

    #[tokio::test]
    async fn reuse_only_matches_complete_ranges_from_the_read_only_source() {
        let path = std::env::temp_dir().join(format!("cdn-extents-{}.bin", std::process::id()));
        let mut out = std::fs::File::create_new(&path).unwrap();
        std::io::Write::write_all(&mut out, b"AAAABBBBCCCC").unwrap();
        drop(out);
        let mut f = tokio::fs::File::open(&path).await.unwrap();
        for (off, s, expected) in [
            (0, b"AAAA", true),
            (4, b"xxxx", false),
            (8, b"CCCC", true),
            (10, b"CCCC", false),
            (u64::MAX, b"AAAA", false),
        ] {
            let got = matching_extent(&mut f, off, 4, &sha(s)).await;
            assert_eq!(got.as_deref(), expected.then_some(s.as_slice()));
        }
        drop(f);
        assert_eq!(std::fs::read(&path).unwrap(), b"AAAABBBBCCCC");
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn preallocated_zeros_differ_but_are_not_corruption() {
        let dir = std::env::temp_dir().join(format!("cdn-disk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("prealloc.bin");
        std::fs::write(&path, vec![0u8; 8]).unwrap();
        let got = disk_chunk(&path, 0, 4, &sha(b"real")).await.unwrap();
        assert_eq!(got, DiskChunk::Differs);
        assert!(!mismatch_is_corruption(false));
        assert!(mismatch_is_corruption(true));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn matching_and_short_files() {
        let dir = std::env::temp_dir().join(format!("cdn-disk2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.bin");
        std::fs::write(&path, b"xxxxreal").unwrap();
        assert_eq!(
            disk_chunk(&path, 4, 4, &sha(b"real")).await.unwrap(),
            DiskChunk::Matches
        );
        assert_eq!(
            disk_chunk(&path, 6, 4, &sha(b"real")).await.unwrap(),
            DiskChunk::Missing
        );
        assert_eq!(
            disk_chunk(&dir.join("absent"), 0, 4, &sha(b"real"))
                .await
                .unwrap(),
            DiskChunk::Missing
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn read_only_files_get_owner_write_until_dropped() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("cdn-ro-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.bin");
        std::fs::write(&path, b"x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o555)).unwrap();
        let mode = || std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let metadata = std::fs::metadata(&path).unwrap();
        let read_only = make_owner_writable(&path, &metadata).await.unwrap();
        assert_eq!(mode(), 0o755);
        drop(read_only);
        assert_eq!(mode(), 0o555);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        assert!(
            make_owner_writable(&path, &metadata)
                .await
                .unwrap()
                .is_none()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
