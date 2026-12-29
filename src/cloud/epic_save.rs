//! Read-only BuildPatch cloud saves. Remote paths are labels, never extraction paths.
use crate::install::epic::reader::{self, Guid, Reader};
use crate::install::{epic::decode_chunk, relative};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};

const MAX_OBJECT: usize = 8 * 1024 * 1024;
const MAX_WINDOW: usize = 16 * 1024 * 1024;
const MAX_FILES: usize = 8192;
const MAX_CHUNKS: usize = 8192;
const MAX_PARTS: usize = 65536;

#[derive(Clone, Copy)]
struct Chunk {
    guid: Guid,
    hash: [u8; 20],
    window: usize,
    bytes: usize,
}

#[derive(Clone)]
struct Part {
    chunk: Chunk,
    start: usize,
    size: usize,
    destination: u64,
}

#[derive(Clone)]
pub(super) struct Save {
    pub(super) name: String,
    pub(super) bytes: u64,
    hash: [u8; 20],
    parts: Vec<Part>,
}

pub(super) fn parse(data: &[u8], app: &str, user: &str) -> Option<Vec<Save>> {
    if data.len() > MAX_OBJECT
        || app.is_empty()
        || app.len() > 256
        || app.contains([':', '/', '\\'])
        || app.chars().any(char::is_control)
        || user.len() != 32
        || !user.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    let body = reader::payload(data, MAX_OBJECT, 21)?;
    let mut manifest = Reader(&body);
    let (version, mut meta) = manifest.section(2)?;
    if !(12..=21).contains(&meta.word()?) || meta.byte()? != 0 {
        return None;
    }
    meta.word()?; // numeric app ID
    if meta.string()? != format!("{app}{user}") {
        return None;
    }
    meta.strings(3)?; // build version and launch fields
    let prerequisites = meta.count(128)?;
    meta.strings(prerequisites + 3)?;
    if version >= 1 {
        meta.string()?; // build ID
    }
    if version >= 2 {
        meta.strings(2)?; // uninstall fields
    }
    meta.finish()?;

    let chunks = read_chunks(&mut manifest)?;
    let saves = read_files(&mut manifest, &chunks)?;
    let (_, mut custom) = manifest.section(0)?;
    let count = custom.count(1024)?;
    custom.strings(count * 2)?; // Never use CloudSaveFolder as a local path.
    custom.finish()?;
    manifest.finish()?;
    Some(saves)
}

fn read_chunks(manifest: &mut Reader<'_>) -> Option<HashMap<Guid, Chunk>> {
    let (_, mut list) = manifest.section(0)?;
    let n = list.count(MAX_CHUNKS)?;
    // The chunk list is column-major, with exactly 57 bytes per chunk.
    if list.0.len() != n * 57 {
        return None;
    }
    let mut ids = Reader(list.take(n * 16)?);
    list.take(n * 8)?; // rolling hashes
    let mut hashes = Reader(list.take(n * 20)?);
    list.take(n)?; // directory groups
    let mut windows = Reader(list.take(n * 4)?);
    let mut chunks = HashMap::with_capacity(n);
    for _ in 0..n {
        let chunk = Chunk {
            guid: ids.guid()?,
            hash: hashes.hash()?,
            window: windows.count(MAX_WINDOW)?,
            bytes: usize::try_from(u64::from_le_bytes(list.array()?)).ok()?,
        };
        if chunk.window == 0
            || !(42..=MAX_OBJECT).contains(&chunk.bytes)
            || chunks.insert(chunk.guid, chunk).is_some()
        {
            return None;
        }
    }
    Some(chunks)
}

fn save_name(value: String) -> Option<String> {
    let name = value.replace('\\', "/");
    if name.len() > 1024
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        || name
            .split('/')
            .any(|p| matches!(p, "" | "." | "..") || p.encode_utf16().count() > 255)
    {
        return None;
    }
    relative(&name).ok()?;
    Some(name)
}

fn read_files(manifest: &mut Reader<'_>, chunks: &HashMap<Guid, Chunk>) -> Option<Vec<Save>> {
    let (version, mut list) = manifest.section(2)?;
    let n = list.count(MAX_FILES)?;
    let mut names = HashSet::new();
    let mut saves = Vec::new();
    for _ in 0..n {
        let name = save_name(list.string()?)?;
        if !names.insert(name.to_lowercase()) {
            return None;
        }
        saves.push(Save {
            name,
            bytes: 0,
            hash: [0; 20],
            parts: Vec::new(),
        });
    }
    for _ in 0..n {
        if !list.string()?.is_empty() {
            // symlinks are not saves
            return None;
        }
    }
    for save in &mut saves {
        save.hash = list.hash()?;
    }
    list.take(n)?; // ignore file attributes
    for _ in 0..n {
        let tags = list.count(128)?;
        list.strings(tags)?;
    }
    let mut budget = MAX_PARTS;
    for save in &mut saves {
        let count = list.count(budget)?;
        budget -= count;
        for _ in 0..count {
            if list.word()? != 28 {
                return None;
            }
            let chunk = *chunks.get(&list.guid()?)?;
            let start = list.count(chunk.window)?;
            let size = list.count(chunk.window - start)?;
            if size == 0 {
                return None;
            }
            save.parts.push(Part {
                chunk,
                start,
                size,
                destination: save.bytes,
            });
            save.bytes = save.bytes.checked_add(size as u64)?;
        }
        if save.bytes == 0 && Sha1::digest([])[..] != save.hash {
            return None;
        }
        // Keep file offsets, then group repeated references to fetch each chunk once.
        save.parts.sort_unstable_by_key(|part| part.chunk.guid);
    }
    if version >= 1 {
        for _ in 0..n {
            if list.count(1)? == 1 {
                list.take(16)?; // optional MD5
            }
        }
        list.strings(n)?; // MIME types
    }
    if version >= 2 {
        list.take(n * 32)?; // additional SHA-256 column
    }
    list.finish()?;
    Some(saves)
}

// Check the complete plan before offering a download or asking for a destination.
pub(super) fn available(save: &Save, present: impl Fn(&str) -> bool) -> bool {
    if save.bytes > super::MAX_COPY_SIZE {
        return false;
    }
    let mut budget = 2 * super::MAX_COPY_SIZE;
    for (index, group) in save
        .parts
        .chunk_by(|a, b| a.chunk.guid == b.chunk.guid)
        .enumerate()
    {
        let chunk = group[0].chunk;
        let [a, b, c, d] = chunk.guid;
        let bytes = chunk.window.max(chunk.bytes) as u64;
        if index >= 1024 || bytes > budget || !present(&format!("{a:08X}{b:08X}{c:08X}{d:08X}")) {
            return false;
        }
        budget -= bytes;
    }
    true
}

pub(super) async fn read(save: &Save, snapshot: &super::epic_api::Snapshot) -> Option<Vec<u8>> {
    restore(save, |guid| async move { snapshot.chunk(&guid).await.ok() }).await
}

async fn restore<F: std::future::Future<Output = Option<Vec<u8>>>>(
    save: &Save,
    mut load: impl FnMut(String) -> F,
) -> Option<Vec<u8>> {
    if !available(save, |_| true) {
        return None;
    }
    let groups = || save.parts.chunk_by(|a, b| a.chunk.guid == b.chunk.guid);
    let mut result = Vec::new();
    result.try_reserve_exact(save.bytes as usize).ok()?;
    result.resize(save.bytes as usize, 0);
    for group in groups() {
        let chunk = group[0].chunk;
        let [a, b, c, d] = chunk.guid;
        let guid = format!("{a:08X}{b:08X}{c:08X}{d:08X}");
        let data = load(guid.clone()).await?;
        if data.len() != chunk.bytes {
            return None;
        }
        let expected = format!("{:x}", sha1::digest::Output::<Sha1>::from(chunk.hash));
        let source = decode_chunk(&data, &guid, Some(&expected))?;
        if source.len() != chunk.window {
            return None;
        }
        for part in group {
            let dest = usize::try_from(part.destination).ok()?;
            result
                .get_mut(dest..dest.checked_add(part.size)?)?
                .copy_from_slice(source.get(part.start..part.start.checked_add(part.size)?)?);
        }
    }
    (Sha1::digest(&result)[..] == save.hash).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::ready, io::Write};

    const APP: &str = "Example";
    const USER: &str = "0123456789abcdef0123456789abcdef";
    const BLOCKS: [&[u8]; 2] = [b"xy3", b"x1245"];

    fn string(value: &str) -> Vec<u8> {
        let mut bytes = (value.len() as u32 + 1).to_le_bytes().to_vec();
        bytes.extend_from_slice(value.as_bytes());
        bytes.push(0);
        bytes
    }

    fn guid(id: u32) -> Vec<u8> {
        [id, 0xabcdef01, 7, 9]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    // One save uses three slices from two chunks. File order differs from
    // GUID order, and neither chunk consists solely of this file's bytes.
    fn sections() -> [Vec<u8>; 4] {
        let mut meta = 18u32.to_le_bytes().to_vec();
        meta.extend([0; 5]);
        meta.extend(string(&format!("{APP}{USER}")));
        meta.extend(string("2026.01.01-00.00.00"));
        meta.extend([0; 24]);

        let mut chunks = 2u32.to_le_bytes().to_vec();
        chunks.extend(guid(1));
        chunks.extend(guid(2));
        chunks.extend([0; 16]);
        for data in BLOCKS {
            chunks.extend_from_slice(&Sha1::digest(data));
        }
        chunks.extend([0; 2]);
        for data in BLOCKS {
            chunks.extend((data.len() as u32).to_le_bytes());
        }
        for data in BLOCKS {
            chunks.extend((data.len() as u64 + 41).to_le_bytes());
        }

        let mut files = 1u32.to_le_bytes().to_vec();
        files.extend(string("slot/save.sav"));
        files.extend([0; 4]);
        files.extend_from_slice(&Sha1::digest(b"12345"));
        files.extend([0; 5]);
        files.extend(3u32.to_le_bytes());
        for (id, offset, size) in [(2, 1u32, 2u32), (1, 2, 1), (2, 3, 2)] {
            files.extend(28u32.to_le_bytes());
            files.extend(guid(id));
            files.extend(offset.to_le_bytes());
            files.extend(size.to_le_bytes());
        }
        [meta, chunks, files, vec![0; 4]]
    }

    fn manifest(parts: &[Vec<u8>; 4], compress: bool) -> Vec<u8> {
        let mut body = Vec::new();
        for section in parts {
            body.extend((section.len() as u32 + 5).to_le_bytes());
            body.push(0);
            body.extend_from_slice(section);
        }
        let hash = Sha1::digest(&body);
        let raw = body.len() as u32;
        if compress {
            let mut stream =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            stream.write_all(&body).unwrap();
            body = stream.finish().unwrap();
        }
        let mut out = 0x44be_c00cu32.to_le_bytes().to_vec();
        out.extend(41u32.to_le_bytes());
        out.extend(raw.to_le_bytes());
        out.extend((body.len() as u32).to_le_bytes());
        out.extend_from_slice(&hash);
        out.push(u8::from(compress));
        out.extend(18u32.to_le_bytes());
        out.extend(body);
        out
    }

    fn encoded(id: u32) -> Vec<u8> {
        let bytes = BLOCKS[id as usize - 1];
        let mut raw = 2986228386u32.to_le_bytes().to_vec();
        raw.extend(1u32.to_le_bytes());
        raw.extend(41u32.to_le_bytes());
        raw.extend((bytes.len() as u32).to_le_bytes());
        raw.extend(guid(id));
        raw.extend([0; 9]);
        raw.extend_from_slice(bytes);
        raw
    }

    #[test]
    fn restores_in_file_order_and_checks_each_hash() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for compressed in [true, false] {
            let data = manifest(&sections(), compressed);
            let mut files = parse(&data, APP, USER).unwrap();
            assert!(available(&files[0], |_| true));
            assert!(!available(&files[0], |_| false));
            assert_eq!(files.len(), 1);
            let save = &mut files[0];
            assert_eq!((&*save.name, save.bytes), ("slot/save.sav", 5));
            let mut calls = Vec::new();
            let restored = rt
                .block_on(restore(save, |guid| {
                    calls.push(guid);
                    ready(Some(encoded(calls.len() as u32)))
                }))
                .unwrap();
            assert_eq!(restored, b"12345".as_slice());
            assert_eq!(
                calls,
                [
                    "00000001ABCDEF010000000700000009",
                    "00000002ABCDEF010000000700000009"
                ]
            );
            let load = |id: String| {
                ready(Some(encoded(if id.starts_with("00000001") {
                    1
                } else {
                    2
                })))
            };
            save.parts[0].chunk.hash[0] ^= 1;
            assert!(rt.block_on(restore(save, load)).is_none());
            save.parts[0].chunk.hash[0] ^= 1;
            save.hash[0] ^= 1;
            assert!(rt.block_on(restore(save, load)).is_none());
            save.bytes = super::super::MAX_COPY_SIZE + 1;
            let no_request =
                |_| -> std::future::Ready<Option<Vec<u8>>> { panic!("oversized file fetched") };
            assert!(rt.block_on(restore(save, no_request)).is_none());
        }
    }

    #[test]
    fn binds_manifest_to_app_and_owner_and_requires_exact_zlib_stream() {
        let data = manifest(&sections(), true);
        assert!(parse(&data, "Other", USER).is_none());
        assert!(parse(&data, APP, &"1".repeat(32)).is_none());
        for n in 0..data.len() {
            assert!(parse(&data[..n], APP, USER).is_none());
        }
        for offset in [0, 4, 8, 12, 16, 36, 37, 41] {
            let mut broken = data.clone();
            broken[offset] ^= 0xff;
            assert!(parse(&broken, APP, USER).is_none());
        }
        let mut extra = data;
        extra.push(0);
        let packed = (extra.len() - 41) as u32;
        extra[12..16].copy_from_slice(&packed.to_le_bytes());
        assert!(parse(&extra, APP, USER).is_none());
    }

    #[test]
    fn rejects_malformed_columns_even_with_a_valid_manifest_hash() {
        for block in 0..4 {
            let mut parts = sections();
            parts[block].pop();
            assert!(parse(&manifest(&parts, false), APP, USER).is_none());
            parts[block] = sections()[block].clone();
            parts[block][..4].fill(0xff);
            assert!(parse(&manifest(&parts, false), APP, USER).is_none());
        }
        let mut parts = sections();
        parts[1][20..36].copy_from_slice(&guid(1));
        assert!(parse(&manifest(&parts, false), APP, USER).is_none());
        for back in [4, 8, 24, 28] {
            let mut parts = sections();
            let pos = parts[2].len() - back;
            parts[2][pos..pos + 4].fill(0xff);
            assert!(parse(&manifest(&parts, false), APP, USER).is_none());
        }
    }

    #[test]
    fn rejects_ambiguous_names_and_unterminated_strings() {
        for name in [
            "..",
            "../name",
            "a//b",
            "a/./b",
            "a/../b",
            "/x",
            r"\\server\save",
            r"C:\slot",
            "file:stream",
            "dir/NUL.txt",
            "a\u{202e}exe",
            "end.",
            "a\0b",
        ] {
            assert!(save_name(name.to_owned()).is_none(), "{name}");
        }
        let mut wide = (-3i32).to_le_bytes().to_vec();
        wide.extend("ЯБ\0".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(Reader(&wide).string().as_deref(), Some("ЯБ"));
        wide.pop();
        assert!(Reader(&wide).string().is_none());
        assert!(Reader(&i32::MIN.to_le_bytes()).string().is_none());
        assert!(Reader(b"\x01\0\0\0a").string().is_none());
    }
}
