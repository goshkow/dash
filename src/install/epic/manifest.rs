//! BuildPatch manifests for Windows games. The asset service compares the
//! publisher's BuildVersion. A later metadata field, BuildId, is unrelated.
use super::{
    reader::{self, Reader},
    DownloadManifest, Packages, CHANGED, MAX_CHUNK, MAX_MANIFEST,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use egs_api::api::types::download_manifest::{FileChunkPart, FileManifestList};
use std::{
    collections::{BTreeSet, HashMap},
    fmt::Write,
};
use url::Url;

const MAX_FILES: usize = 1_000_000;
const MAX_CHUNKS: usize = 1_000_000;
const MAX_PARTS: usize = 2_000_000;
// Plain game builds through level 24 use the same ChunksV5 layout as 22.
// Storage flags, section versions and secret GUIDs are checked separately.
pub(super) const LATEST_GAME_VERSION: u32 = 24;

fn guid(r: &mut Reader<'_>) -> Option<String> {
    let [a, b, c, d] = r.guid()?;
    Some(format!("{a:08x}{b:08x}{c:08x}{d:08x}"))
}

fn sha(r: &mut Reader<'_>) -> Option<String> {
    let mut hash = String::with_capacity(40);
    for byte in r.take(20)? {
        write!(&mut hash, "{byte:02x}").ok()?;
    }
    Some(hash)
}

pub(super) fn parse(data: &[u8]) -> Option<DownloadManifest> {
    plan(data, &Packages::default()).ok()?.map(|(m, _)| m)
}

// Invalid bytes can be retried on a mirror. A verified manifest missing
// selected components requires action, not repeated downloads of the same data.
pub(super) fn plan(
    data: &[u8],
    packages: &Packages,
) -> super::Result<Option<(DownloadManifest, Packages)>> {
    let tags = (!packages.requested.is_empty()).then_some(&packages.requested);
    let mut selection = Selection::new(tags).ok_or(CHANGED)?;
    let Some(mut m) = decode(data, &mut selection) else {
        return Ok(None);
    };
    let confirmed = selection.apply(&mut m.file_manifest_list)?;
    if !packages.confirmed.is_subset(&confirmed) {
        return Err(CHANGED);
    }
    Ok(Some((
        m,
        Packages {
            requested: packages.requested.clone(),
            confirmed,
            ..Default::default()
        },
    )))
}

// Record one small mask per file for the optional-component picker. Keep
// the same decoder (and checks for unselected files) as regular downloads.
pub(super) fn catalogue(data: &[u8], name: &str) -> Option<(DownloadManifest, Vec<u32>)> {
    let mut selection = Selection::new(None)?;
    selection.name = Some(name);
    let m = decode(data, &mut selection)?;
    (selection.masks.len() == m.file_manifest_list.len()).then_some((m, selection.masks))
}

// Retain the publisher's base selection when editing an imported game.
// An unselected language or game mode is not a mandatory file just because
// DASH has no switch for its tag. Untagged files are always retained.
pub(super) fn imported_catalogue(
    data: &[u8],
    name: &str,
    packages: &Packages,
) -> Option<(DownloadManifest, Vec<u32>, BTreeSet<String>)> {
    let mut selection = Selection::new(Some(&packages.requested))?;
    selection.name = Some(name);
    let mut m = decode(data, &mut selection)?;
    if selection.masks.len() != m.file_manifest_list.len()
        || selection.keep.len() != selection.masks.len()
    {
        return None;
    }
    let mut keep = selection.keep.iter();
    m.file_manifest_list
        .retain(|_| keep.next().copied().unwrap_or(false));
    let mut keep = selection.keep.into_iter();
    selection.masks.retain(|_| keep.next().unwrap_or(false));
    Some((m, selection.masks, selection.options))
}

pub(super) fn binary_metadata(body: &mut Reader<'_>) -> Option<DownloadManifest> {
    let (version, mut meta) = body.section(2)?;
    let level = meta.word()?;
    if !(12..=LATEST_GAME_VERSION).contains(&level) || meta.byte()? != 0 {
        return None;
    }
    let m = DownloadManifest {
        manifest_file_version: level.into(),
        app_id: meta.word()?.into(),
        app_name_string: meta.string()?,
        build_version_string: meta.string()?,
        launch_exe_string: meta.string()?,
        launch_command: meta.string()?,
        ..Default::default()
    };
    let prereqs = meta.count(1024)?;
    meta.strings(prereqs + 3)?;
    if version >= 1 {
        meta.string()?; // BuildId does not replace BuildVersion.
    }
    if version >= 2 {
        meta.strings(2)?; // Do not execute uninstall commands.
    }
    meta.finish()?;
    Some(m)
}

fn decode(data: &[u8], selection: &mut Selection<'_>) -> Option<DownloadManifest> {
    if data.len() > MAX_MANIFEST {
        return None;
    }
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    if data.trim_ascii_start().starts_with(b"{") {
        // Legacy JSON uses the older chunk names. Ignore any embedded URLs.
        let m: DownloadManifest = std::panic::catch_unwind(|| serde_json::from_slice(data))
            .ok()?
            .ok()?;
        if m.manifest_file_version >= 22 || m.file_manifest_list.len() > MAX_FILES {
            return None;
        }
        let mut remaining = MAX_PARTS;
        for file in &m.file_manifest_list {
            remaining = remaining.checked_sub(file.file_chunk_parts.len())?;
            if file.file_chunk_parts.iter().any(|part| {
                part.size == 0
                    || part
                        .offset
                        .checked_add(part.size)
                        .is_none_or(|end| end > MAX_CHUNK as u128)
                    || !m.chunk_hash_list.contains_key(&part.guid)
                    || !m.data_group_list.contains_key(&part.guid)
            }) {
                return None;
            }
        }
        selection.read_json(data)?;
        return Some(m);
    }
    let payload = reader::payload(data, 256 * 1024 * 1024, LATEST_GAME_VERSION)?;
    let mut body = Reader(&payload);
    let mut m = binary_metadata(&mut body)?;
    let windows = chunks(&mut body, &mut m)?;
    m.file_manifest_list = files(&mut body, &windows, selection)?;
    // Custom fields may include long publisher-specific strings. Validate
    // the two columns without allocating or using any publisher commands.
    let (version, mut custom) = body.section(3)?;
    // egs-api's legacy writer emits a single zero for absent v0 fields.
    // Other versions still require a complete u32 count.
    if version != 0 || custom.0 != [0] {
        let count = custom.count(65_536)?;
        for _ in 0..count * 2 {
            let n = i32::from_le_bytes(custom.array()?);
            if n == 0 {
                continue;
            }
            let width = if n < 0 { 2 } else { 1 };
            let size = (n.unsigned_abs() as usize).checked_mul(width)?;
            custom.take(size)?.strip_suffix(&[0_u8; 2][..width])?;
        }
        // Newer versions can append opaque extension data inside this block.
    }
    body.finish()?;
    Some(m)
}

// Selection is deliberately separate from parsing. A malformed record must
// fail validation even if its package won't be installed on this machine.
struct Selection<'a> {
    tags: Option<&'a BTreeSet<String>>,
    keep: Vec<bool>,
    named: bool,
    matched: BTreeSet<String>,
    name: Option<&'a str>,
    masks: Vec<u32>,
    options: BTreeSet<String>,
}

pub(super) fn usable(tag: &str) -> bool {
    tag.is_empty()
        || (tag.len() <= 4096 && !tag.trim().is_empty() && !tag.chars().any(char::is_control))
}

impl<'a> Selection<'a> {
    fn new(tags: Option<&'a BTreeSet<String>>) -> Option<Self> {
        if tags.is_some_and(|set| set.len() > 4096 || set.iter().any(|tag| !usable(tag))) {
            return None;
        }
        Some(Self {
            tags,
            keep: Vec::new(),
            named: false,
            matched: BTreeSet::new(),
            name: None,
            masks: Vec::new(),
            options: BTreeSet::new(),
        })
    }

    fn file(&mut self, count: usize, mut next: impl FnMut() -> Option<String>) -> Option<()> {
        if count > 1024 {
            return None;
        }
        let mut include = count == 0 || self.tags.is_none();
        let mut mask = 0;
        let mut required = false;
        for _ in 0..count {
            let tag = next()?;
            if !usable(&tag) {
                return None;
            }
            if let Some(name) = self.name {
                let bit = super::selection::group(name, &tag);
                required |= bit == 0
                    && (tag.is_empty() || self.tags.is_none_or(|tags| tags.contains(&tag)));
                if bit != 0 && self.tags.is_some() {
                    self.options.insert(tag.clone());
                    if self.options.len() > 4096 {
                        return None;
                    }
                }
                mask |= bit;
            }
            if tag.is_empty() {
                include = true;
            } else {
                self.named = true;
                if self.tags.is_some_and(|set| set.contains(&tag)) {
                    self.matched.insert(tag);
                    include = true;
                }
            }
        }
        if self.name.is_some() {
            self.masks.push(if required { 0 } else { mask });
            if self.tags.is_some() {
                self.keep.push(include || mask != 0);
            }
        } else {
            self.keep.push(include);
        }
        Some(())
    }

    fn read_json(&mut self, data: &[u8]) -> Option<()> {
        // egs-api discards InstallTags. Read this column separately from the
        // same immutable input, in the same file order, without a JSON tree.
        #[derive(serde::Deserialize)]
        struct Tags {
            #[serde(rename = "FileManifestList")]
            files: Vec<FileTags>,
        }
        #[derive(serde::Deserialize)]
        struct FileTags {
            #[serde(rename = "InstallTags", default)]
            tags: Vec<String>,
            #[serde(rename = "SymlinkTarget", default)]
            symlink: String,
        }
        let columns = serde_json::from_slice::<Tags>(data).ok()?;
        for file in columns.files {
            if !file.symlink.is_empty() {
                return None;
            }
            let mut tags = file.tags.into_iter();
            self.file(tags.len(), || tags.next())?;
        }
        Some(())
    }

    fn apply(self, files: &mut Vec<FileManifestList>) -> super::Result<BTreeSet<String>> {
        if self.keep.len() != files.len() {
            return Err(CHANGED);
        }
        let Some(tags) = self.tags else {
            return Ok(self.matched);
        };
        // The entire named selection going stale may mean a publisher
        // renamed the packages. Don't publish only the common files.
        if self.named && self.matched.is_empty() && tags.iter().any(|tag| !tag.is_empty()) {
            return Err(CHANGED);
        }
        let mut keep = self.keep.into_iter();
        files.retain(|_| keep.next().unwrap_or(false));
        (!files.is_empty()).then_some(self.matched).ok_or(CHANGED)
    }
}

fn chunks(body: &mut Reader<'_>, m: &mut DownloadManifest) -> Option<HashMap<String, usize>> {
    let (_, mut list) = body.section(0)?;
    let n = list.count(MAX_CHUNKS)?;
    let v5 = m.manifest_file_version >= 22;
    if list.0.len() != n * if v5 { 93 } else { 57 } {
        return None;
    }
    let mut ids = Reader(list.take(n * 16)?);
    let mut hashes = Reader(list.take(n * 8)?);
    let mut digests = Reader(list.take(n * 20)?);
    let mut groups = Reader(list.take(n)?);
    let mut sizes = Reader(list.take(n * 4)?);
    // Chunks are transferred as encoded files. The preceding window sizes
    // describe the decoded data and cannot be used for a download budget.
    let mut encoded = Reader(list.take(n * 8)?);
    if v5 {
        // Plain ChunksV5 use a zero secret GUID. Reject protected packages.
        if list.take(n * 16)?.iter().any(|&b| b != 0) {
            return None;
        }
        list.take(n * (4 + 16))?;
    }
    list.finish()?;
    let mut windows = HashMap::with_capacity(n);
    let mut sha_list = HashMap::with_capacity(n);
    for _ in 0..n {
        let id = guid(&mut ids)?;
        let window = sizes.count(MAX_CHUNK)?;
        if window == 0 || windows.insert(id.clone(), window).is_some() {
            return None;
        }
        m.chunk_hash_list
            .insert(id.clone(), u64::from_le_bytes(hashes.array()?).into());
        let bytes = u64::from_le_bytes(encoded.array()?);
        m.chunk_filesize_list.insert(id.clone(), bytes.into());
        m.data_group_list.insert(id.clone(), groups.byte()?.into());
        sha_list.insert(id, sha(&mut digests)?);
    }
    m.chunk_sha_list = Some(sha_list);
    Some(windows)
}

fn files(
    body: &mut Reader<'_>,
    windows: &HashMap<String, usize>,
    selection: &mut Selection<'_>,
) -> Option<Vec<FileManifestList>> {
    let (version, mut list) = body.section(2)?;
    let n = list.count(MAX_FILES)?;
    if n > list.0.len() / 37 {
        return None;
    }
    let mut files = Vec::with_capacity(n);
    for _ in 0..n {
        files.push(FileManifestList {
            filename: list.string()?,
            ..Default::default()
        });
    }
    for _ in 0..n {
        if !list.string()?.is_empty() {
            return None;
        } // symlink
    }
    for file in &mut files {
        file.file_hash = sha(&mut list)?;
    }
    list.take(n)?; // file flags
    for _ in 0..n {
        let count = list.count(1024)?;
        selection.file(count, || list.string())?;
    }
    let mut remaining = MAX_PARTS;
    for file in &mut files {
        let count = list.count(remaining)?;
        remaining -= count;
        for _ in 0..count {
            if list.word()? != 28 {
                return None;
            }
            let id = guid(&mut list)?;
            let window = *windows.get(&id)?;
            let offset = list.count(window)?;
            let size = list.count(window - offset)?;
            if size == 0 {
                return None;
            }
            file.file_chunk_parts.push(FileChunkPart {
                guid: id,
                offset: offset as u128,
                size: size as u128,
                link: None,
            });
        }
    }
    if version >= 1 {
        for _ in 0..n {
            if list.count(1)? == 1 {
                list.take(16)?;
            }
        }
        list.strings(n)?;
    }
    if version >= 2 {
        list.take(n * 32)?;
    }
    list.finish()?;
    Some(files)
}

// Generate only the URLs needed after local checks, without cloning archive
// tables or trusting links embedded in a JSON manifest.
pub(super) fn link(m: &DownloadManifest, id: &str) -> Option<Url> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let root = m.custom_fields.as_ref()?.get("SourceURL")?;
    let group = u8::try_from(*m.data_group_list.get(id)?).ok()?;
    let hash = u64::try_from(*m.chunk_hash_list.get(id)?).ok()?;
    let dir = match u32::try_from(m.manifest_file_version).ok()? {
        0..=2 => "Chunks",
        3..=5 => "ChunksV2",
        6..=14 => "ChunksV3",
        15..=21 => "ChunksV4",
        22..=LATEST_GAME_VERSION => {
            let mut raw = [0; 16];
            for (i, dst) in raw.chunks_exact_mut(4).enumerate() {
                dst.copy_from_slice(
                    &u32::from_str_radix(&id[i * 8..i * 8 + 8], 16)
                        .ok()?
                        .to_le_bytes(),
                );
            }
            let hash = URL_SAFE_NO_PAD.encode(hash.to_le_bytes());
            let guid = URL_SAFE_NO_PAD.encode(raw);
            return Url::parse(&format!(
                "{root}/ChunksV5/plain/{group:02}/{hash}_{guid}.chunk"
            ))
            .ok();
        }
        _ => return None,
    };
    let id = id.to_ascii_uppercase();
    Url::parse(&format!("{root}/{dir}/{group:02}/{hash:016X}_{id}.chunk")).ok()
}

#[cfg(test)]
mod tests;
