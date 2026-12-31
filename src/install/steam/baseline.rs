//! Steam's last completed installation. These records describe which files
//! *should* be present. The caller still checks the live files before reuse,
//! and independently hashes every candidate before removing an imported copy.
use super::{is_local_folder, library, manifest_hash, partial, relative, Inventory, Path, PathBuf};
use keyvalues_parser::{Obj, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use steam_vent_proto::{
    content_manifest::{content_manifest_payload::FileMapping, ContentManifestMetadata},
    protobuf::{CodedInputStream, Message},
};

#[derive(PartialEq, Eq)]
struct Installation {
    updated: u64,
    depots: BTreeMap<u32, (u64, u64)>, // Installed manifest ID and original bytes.
}

fn field<'a, 't>(obj: &'a Obj<'t>, name: &str) -> Option<&'a Value<'t>> {
    let mut values = obj
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .flat_map(|(_, rows)| rows);
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

fn number(obj: &Obj<'_>, name: &str) -> Option<u64> {
    let s = field(obj, name)?.get_str()?;
    s.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
    s.parse().ok()
}

impl Installation {
    fn read(dir: &Path, appid: u32, build: &str) -> Option<Self> {
        if matches!(appid, 0 | u32::MAX)
            || !is_local_folder(dir)
            || !build.bytes().all(|b| b.is_ascii_digit())
            || build.parse::<u64>().ok()? == 0
        {
            return None;
        }
        let apps = partial::steamapps(dir)?;
        let file = partial::source(apps, Path::new(&format!("appmanifest_{appid}.acf")))?;
        let mut text = String::new();
        if file
            .take(partial::MAX_MANIFEST + 1)
            .read_to_string(&mut text)
            .ok()? as u64
            > partial::MAX_MANIFEST
        {
            return None;
        }
        // The VDF parser descends recursively. Real ACF files are shallow.
        // Decline unusual syntax instead of allowing an unbounded nesting.
        let mut depth = 0u8;
        for b in text.bytes() {
            match b {
                b'{' if depth >= 16 => return None,
                b'{' => depth += 1,
                b'}' => depth = depth.checked_sub(1)?,
                _ => {}
            }
        }
        let kv = keyvalues_parser::parse(text.trim_start_matches('\u{feff}')).ok()?;
        if !kv.key.eq_ignore_ascii_case("AppState") || !kv.bases.is_empty() {
            return None;
        }
        let fields = kv.value.get_obj()?;
        let folder = field(fields, "installdir")?.get_str()?;
        let updated = number(fields, "LastUpdated")?;
        if number(fields, "appid")? != u64::from(appid)
            || !folder.eq_ignore_ascii_case(dir.file_name()?.to_str()?)
            || field(fields, "buildid")?.get_str()? != build
            || !matches!(number(fields, "StateFlags")?, 4 | 6)
            || updated == 0
            || updated > library::now()
            || fields
                .keys()
                .any(|k| k.eq_ignore_ascii_case("StagedDepots"))
            || (fields
                .keys()
                .any(|k| k.eq_ignore_ascii_case("UpdateResult"))
                && number(fields, "UpdateResult")? != 0)
        {
            return None;
        }
        let installed = field(fields, "InstalledDepots")?.get_obj()?;
        if installed.is_empty() || installed.len() > 1024 {
            return None;
        }
        let mut depots = BTreeMap::new();
        let mut total = 0u64;
        for (name, rows) in installed.iter() {
            let [row] = rows.as_slice() else { return None };
            let id = name.parse::<u32>().ok()?;
            let row = row.get_obj()?;
            let gid = number(row, "manifest")?;
            let size = number(row, "size")?;
            if matches!(id, 0 | u32::MAX)
                || name.as_ref() != id.to_string()
                || matches!(gid, 0 | u64::MAX)
                || depots.insert(id, (gid, size)).is_some()
            {
                return None;
            }
            total = total.checked_add(size)?;
        }
        (total > 0 && total == number(fields, "SizeOnDisk")?).then_some(Self { updated, depots })
    }

    fn files(&self, roots: &[PathBuf]) -> Option<Files> {
        let mut files = Files::new();
        let mut budget = 256u64 << 20;
        for (&depot, &(gid, size)) in &self.depots {
            let name = format!("{depot}_{gid}.manifest");
            // A partial copy in the managed cache must not mask Steam's
            // complete copy. Parsing can fail after producing some entries.
            let candidate = roots.iter().find_map(|dir| {
                let file = partial::source(dir, Path::new(&name))?;
                let len = file.metadata().ok()?.len();
                budget = budget.checked_sub(len)?;
                let mut data = Vec::with_capacity(len as usize);
                if file.take(len + 1).read_to_end(&mut data).ok()? as u64 != len {
                    return None;
                }
                let mut entries = Files::new();
                read_manifest(&data, depot, gid, size, &mut entries)?;
                Some(entries)
            })?;
            if candidate.len() > MAX_FILES - files.len()
                || candidate.keys().any(|key| files.contains_key(key))
            {
                return None;
            }
            files.extend(candidate);
        }
        // A regular file cannot also be a parent of another mounted file.
        if files.is_empty()
            || files.keys().any(|path| {
                path.match_indices('\\')
                    .any(|(n, _)| files.contains_key(&path[..n]))
            })
        {
            return None;
        }
        Some(files)
    }
}

fn caches() -> Vec<PathBuf> {
    [
        crate::native::steam_runtime::managed_root(),
        crate::native::steam_folder(),
    ]
    .into_iter()
    .map(|dir| dir.join("depotcache"))
    .filter(|dir| is_local_folder(dir))
    .collect()
}

struct Previous {
    depot: u32,
    path: PathBuf,
    size: u64,
    hash: String,
    layout: Vec<u32>,
}

type Files = HashMap<String, Previous>;
const MAX_FILES: usize = 1_000_000;

fn section<'a>(input: &mut &'a [u8], magic: u32) -> Option<&'a [u8]> {
    let (header, bytes) = input.split_at_checked(8)?;
    if header[..4] != magic.to_le_bytes() {
        return None;
    }
    let size = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
    let (body, rest) = bytes.split_at_checked(size)?;
    *input = rest;
    Some(body)
}

fn read_manifest(data: &[u8], depot: u32, gid: u64, size: u64, files: &mut Files) -> Option<()> {
    let mut input = data;
    let payload = section(&mut input, 0x71F617D0)?;
    let metadata = section(&mut input, 0x1F4812BE)?;
    let signature = section(&mut input, 0x1B81B817)?;
    if input != 0x32C415ABu32.to_le_bytes() || metadata.len() > 4096 || signature.len() > 4096 {
        return None;
    }
    let meta = ContentManifestMetadata::parse_from_bytes(metadata).ok()?;
    // Steam stores decrypted names in its local cache. Its clear CRC includes
    // the little-endian payload length and excludes the opening magic.
    if meta.depot_id() != depot
        || meta.gid_manifest() != gid
        || meta.cb_disk_original != Some(size)
        || meta.creation_time() == 0
        || meta.filenames_encrypted()
        || meta.crc_clear != Some(crc32fast::hash(&data[4..8 + payload.len()]))
    {
        return None;
    }
    // Stream repeated FileMapping messages so chunk tables for every old
    // depot need not coexist with the new manifests in memory.
    let mut stream = CodedInputStream::from_bytes(payload);
    let mut total = 0u64;
    while let Some(tag) = stream.read_raw_tag_or_eof().ok()? {
        if tag != 10 || files.len() >= MAX_FILES {
            return None;
        }
        // A corrupt mapping consisting of empty repeated chunks must not
        // expand to a vector sized for the entire manifest.
        let bytes = stream.read_raw_varint32().ok()?;
        if bytes > 4 << 20 {
            return None;
        }
        let start = stream.pos() as usize;
        stream.skip_raw_bytes(bytes).ok()?;
        let f = FileMapping::parse_from_bytes(payload.get(start..stream.pos() as usize)?).ok()?;
        if f.flags() & 512 != 0 || !f.linktarget().is_empty() || f.filename().len() > 32767 {
            return None;
        }
        let path = relative(f.filename()).ok()?;
        if f.flags() & 64 != 0 {
            if f.size() != 0 {
                return None;
            }
            continue;
        }
        let len = f.size?;
        let sha = f.sha_content();
        if (!sha.is_empty() && sha.len() != 20)
            || (len != 0 && (sha == super::EMPTY_SHA1 || sha.iter().all(|&b| b == 0)))
            || (!sha.is_empty() && sha.iter().all(|&b| b == 255))
        {
            return None;
        }
        let hash = manifest_hash(sha.to_vec(), len).ok()?;
        let key = path.to_str()?.to_lowercase();
        // DepotDownloader matches old chunk IDs regardless of their new
        // offset. Recover the old boundaries for imported games too. They
        // are hints only: delta::plan_file hashes the actual source blocks.
        let layout = previous_layout(f, len).unwrap_or_default();
        let file = Previous {
            layout,
            depot,
            path,
            size: len,
            hash,
        };
        // ACF doesn't prove the order of previous DLC overlays. Never pick
        // one of two producers by the order of a map iteration.
        if files.insert(key, file).is_some() {
            return None;
        }
        total = total.checked_add(len)?;
    }
    (total == size).then_some(())
}

fn previous_layout(mut file: FileMapping, size: u64) -> Option<Vec<u32>> {
    if file.chunks.len() < 2 {
        return None;
    }
    file.chunks.sort_unstable_by_key(|c| c.offset());
    let mut offset = 0u64;
    let mut out = Vec::with_capacity(file.chunks.len());
    for block in file.chunks {
        let n = block.cb_original();
        if block.offset() != offset || n == 0 || n > 64 << 20 {
            return None;
        }
        offset = offset.checked_add(u64::from(n))?;
        out.push(n);
    }
    (offset == size).then_some(out)
}

pub(super) struct Baseline {
    updated: u64,
    target: HashSet<(u32, u64)>,
    files: Option<Files>,
}

impl Baseline {
    pub(super) fn load(
        dir: &Path,
        appid: u32,
        installed_build: &str,
        depots: &[(u32, u64)],
    ) -> Option<Self> {
        let installed = Installation::read(dir, appid, installed_build)?;
        let mut target = HashSet::new();
        let mut ids = HashSet::new();
        for &(id, gid) in depots {
            if matches!(gid, 0 | u64::MAX) || !ids.insert(id) {
                return None;
            }
            if installed.depots.contains_key(&id) {
                target.insert((id, gid));
            }
        }
        if target.is_empty() {
            return None;
        }
        // Only a single installed depot rules out a shadowing old DLC
        // without looking at the old paths.
        let direct = installed.depots.len() == 1
            && target.len() == 1
            && target
                .iter()
                .all(|(id, gid)| installed.depots[id].0 == *gid);
        let files = if direct {
            None
        } else {
            Some(installed.files(&caches())?)
        };
        Some(Self {
            updated: installed.updated,
            target,
            files,
        })
    }

    pub(super) fn layout(&self, key: &str) -> Option<&[u32]> {
        let lengths = &self.files.as_ref()?.get(key)?.layout;
        (!lengths.is_empty()).then_some(lengths)
    }

    pub(super) fn paths(&self) -> impl Iterator<Item = ((u64, &str), &Path)> {
        self.files
            .iter()
            .flat_map(|files| files.values())
            .map(|f| ((f.size, f.hash.as_str()), f.path.as_path()))
    }

    pub(super) fn unchanged(
        &self,
        depot: (u32, u64),
        relative: &Path,
        size: u64,
        hash: &str,
    ) -> Option<u64> {
        if !self.target.contains(&depot) {
            return None;
        }
        if let Some(files) = &self.files {
            let previous = files.get(&relative.to_str()?.to_lowercase())?;
            if previous.depot != depot.0 || previous.size != size || previous.hash != hash {
                return None;
            }
        }
        Some(self.updated)
    }
}

#[derive(PartialEq, Eq)]
pub(in crate::install) struct Revision(Installation);

impl Revision {
    pub(in crate::install) fn updated(&self) -> u64 {
        self.0.updated
    }
}

pub(in crate::install) fn removal_revision(
    dir: &Path,
    appid: u32,
    installed_build: &str,
) -> Option<Revision> {
    Installation::read(dir, appid, installed_build).map(Revision)
}

pub(in crate::install) fn removal_files(
    dir: &Path,
    appid: u32,
    installed_build: &str,
) -> Option<Inventory> {
    let files = Installation::read(dir, appid, installed_build)?.files(&caches())?;
    Some(
        files
            .into_values()
            .map(|f| (f.path, (f.size, f.hash)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use steam_vent_proto::content_manifest::ContentManifestPayload;

    const ACF: &str = r#""AppState" {
        "appid" "42" "installdir" "Example" "buildid" "500"
        "StateFlags" "6" "LastUpdated" "1234" "SizeOnDisk" "10"
        "InstalledDepots" { "43" { "manifest" "701" "size" "10" } }
    }"#;

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let apps = tmp.path().join("steamapps");
        let dir = apps.join("common/Example");
        fs::create_dir_all(&dir).unwrap();
        let acf = apps.join("appmanifest_42.acf");
        fs::write(&acf, ACF).unwrap();
        (tmp, dir, acf)
    }

    fn manifest(name: &str, hash: u8) -> Vec<u8> {
        manifest_with_size(name, hash, 10)
    }

    fn manifest_with_size(name: &str, hash: u8, size: u64) -> Vec<u8> {
        let mut file = FileMapping::new();
        file.set_filename(name.to_owned());
        file.set_size(size);
        file.set_sha_content(vec![hash; 20]);
        let mut payload = ContentManifestPayload::new();
        payload.mappings.push(file);
        let payload = payload.write_to_bytes().unwrap();
        let mut buf = 0x71F617D0u32.to_le_bytes().to_vec();
        buf.extend((payload.len() as u32).to_le_bytes());
        buf.extend(payload);
        let mut meta = ContentManifestMetadata::new();
        meta.set_depot_id(43);
        meta.set_gid_manifest(701);
        meta.set_cb_disk_original(10);
        meta.set_creation_time(100);
        meta.set_filenames_encrypted(false);
        meta.set_crc_clear(crc32fast::hash(&buf[4..]));
        let meta = meta.write_to_bytes().unwrap();
        buf.extend(0x1F4812BEu32.to_le_bytes());
        buf.extend((meta.len() as u32).to_le_bytes());
        buf.extend(meta);
        buf.extend(0x1B81B817u32.to_le_bytes());
        buf.extend(0u32.to_le_bytes());
        buf.extend(0x32C415ABu32.to_le_bytes());
        buf
    }

    #[test]
    fn steam_baseline_requires_unambiguous_completed_installation() {
        let (_tmp, dir, acf) = fixture();
        let load = || Baseline::load(&dir, 42, "500", &[(43, 701)]);
        let base = load().unwrap();
        assert_eq!(
            base.unchanged((43, 701), Path::new("x"), 10, &"a".repeat(40)),
            Some(1234)
        );
        assert!(base
            .unchanged((43, 702), Path::new("x"), 10, &"a".repeat(40))
            .is_none());
        assert!(Baseline::load(&dir, 42, "501", &[(43, 701)]).is_none());
        assert!(Baseline::load(&dir, 42, "500", &[(43, 701), (43, 702)]).is_none());
        for invalid in [
            ACF.replace("42", "41"),
            ACF.replace("Example", "Another"),
            ACF.replace("1234", "18446744073709551615"),
            ACF.replace("1234", "0"),
            ACF.replace(r#""6""#, r#""1028""#),
            ACF.replace(r#""SizeOnDisk" "10""#, r#""SizeOnDisk" "9""#),
            ACF.replace(r#""appid""#, r#""AppID" "42" "appid""#),
            ACF.replace(r#""manifest""#, r#""MANIFEST" "701" "manifest""#),
            ACF.replace(
                r#""InstalledDepots""#,
                r#""StagedDepots" {} "InstalledDepots""#,
            ),
        ] {
            fs::write(&acf, invalid).unwrap();
            assert!(load().is_none());
        }
        fs::write(&acf, ACF.replace(r#""6""#, r#""4""#)).unwrap();
        assert!(load().is_some());
    }

    #[test]
    fn steam_baseline_tries_the_next_cache_without_leaking_partial_mappings() {
        let (tmp, dir, _) = fixture();
        let revision = removal_revision(&dir, 42, "500").unwrap();
        assert_eq!(revision.updated(), 1234);
        let roots = [tmp.path().join("managed"), tmp.path().join("native")];
        for root in &roots {
            fs::create_dir(root).unwrap();
        }
        let name = "43_701.manifest";
        fs::write(roots[1].join(name), manifest("Data/File", 17)).unwrap();
        for broken in [
            Vec::new(),
            // A valid CRC and header, but the final total fails after insertion.
            manifest_with_size("Data/File", 18, 9),
            manifest_with_size("Wrong/File", 19, 9),
        ] {
            fs::write(roots[0].join(name), broken).unwrap();
            assert!(revision.0.files(&roots[..1]).is_none());
            let files = revision.0.files(&roots).unwrap();
            assert_eq!(files.len(), 1);
            assert_eq!(files[r"data\file"].hash, "1".repeat(40));
        }
    }

    #[test]
    fn steam_baseline_compares_files_across_versions_and_refuses_partial_inventory() {
        let (tmp, dir, _) = fixture();
        let roots = [tmp.path().to_owned()];
        let mut installation = Installation::read(&dir, 42, "500").unwrap();
        assert!(installation.files(&roots).is_none());
        fs::write(
            tmp.path().join("43_701.manifest"),
            manifest("Data/File", 17),
        )
        .unwrap();
        let base = Baseline {
            updated: installation.updated,
            target: HashSet::from([(43, 702), (44, 703)]),
            files: installation.files(&roots),
        };
        assert!(base.files.is_some());
        let rel = Path::new(r"data\FILE");
        let hash = "1".repeat(40);
        let old_paths = super::super::previous_paths(None, Some(&base));
        assert_eq!(
            old_paths.get(&(10, hash.as_str())).copied(),
            Some(Path::new(r"Data\File"))
        );
        assert!(old_paths.get(&(9, hash.as_str())).is_none());
        assert!(old_paths.get(&(10, "unchanged-size-only")).is_none());
        assert_eq!(base.unchanged((43, 702), rel, 10, &hash), Some(1234));
        assert!(base.unchanged((43, 702), rel, 9, &hash).is_none());
        assert!(base.unchanged((44, 703), rel, 10, &hash).is_none());
        assert!(base
            .unchanged((43, 702), rel, 10, &"2".repeat(40))
            .is_none());
        installation.depots.insert(44, (703, 10));
        assert!(installation.files(&roots).is_none());
    }

    #[test]
    fn steam_baseline_rejects_bad_cache_and_ambiguous_paths() {
        let mut files = Files::new();
        let mut data = manifest("Data/File", 17);
        read_manifest(&data, 43, 701, 10, &mut files).unwrap();
        assert!(read_manifest(&manifest(r"DATA\file", 18), 43, 701, 10, &mut files).is_none());
        let parse = |b: &[u8]| read_manifest(b, 43, 701, 10, &mut Files::new());
        for invalid in [
            manifest("../bad", 1),
            manifest("file", 0),
            manifest("file", 255),
        ] {
            assert!(parse(&invalid).is_none());
        }
        assert!(read_manifest(&data, 43, 702, 10, &mut Files::new()).is_none());
        assert!(read_manifest(&data, 42, 701, 10, &mut Files::new()).is_none());
        assert!(read_manifest(&data, 43, 701, 11, &mut Files::new()).is_none());
        assert!(parse(&data[..data.len() - 1]).is_none());
        data[14] ^= 1;
        assert!(parse(&data).is_none());
    }

    #[test]
    #[ignore = "read-only check of the local Path of Exile 2 27643583 → 27775983 caches"]
    fn steam_baseline_local_poe_update() {
        use crate::install::{tests::progress, transaction::Payload};
        use std::{sync::atomic::Ordering, time::Instant};

        let Some(dir) = std::env::var_os("DASH_POE_FIXTURE") else {
            println!("Skipped: set DASH_POE_FIXTURE to the local game directory.");
            return;
        };
        let dir = Path::new(&dir);
        if library::installed_build(dir, 2694490).as_deref() != Some("27643583") {
            println!("Skipped: the expected local installation has changed.");
            return;
        }
        let depots = [
            (2694491, 929911663210155425),
            (2694492, 2235380423009006839),
        ];
        let start = Instant::now();
        let base = Baseline::load(dir, 2694490, "27643583", &depots).unwrap();
        let baseline = start.elapsed();
        let installed = removal_files(dir, 2694490, "27643583").unwrap();
        assert_eq!(installed.len(), 64475);
        assert_eq!(installed.values().map(|s| s.0).sum::<u64>(), 154852134505);
        let latest = Installation {
            updated: 0,
            depots: BTreeMap::from([
                (2694491, (depots[0].1, 140108262142)),
                (2694492, (depots[1].1, 14743872363)),
            ]),
        }
        .files(&caches())
        .unwrap();
        let mut payload = Payload::default();
        let progress = progress();
        let mut reused = 0usize;
        let mut bytes = 0u64;
        let mut changed = Vec::new();
        let mut ordered: Vec<_> = latest.values().collect();
        ordered.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        let start = Instant::now();
        for f in ordered {
            let depot = *depots.iter().find(|d| d.0 == f.depot).unwrap();
            if let Some(updated) = base.unchanged(depot, &f.path, f.size, &f.hash) {
                if payload
                    .reuse_steam_data(dir, &f.path, f.size, &f.hash, std::time::UNIX_EPOCH + std::time::Duration::from_secs(updated), &progress)
                    .unwrap()
                {
                    reused += 1;
                    bytes += f.size;
                }
            } else {
                changed.push(f.path.to_str().unwrap());
            }
        }
        let inspect = start.elapsed();
        let start = Instant::now();
        let locks = payload.lock_reused(dir, &progress).unwrap();
        let lock = start.elapsed();
        let hashed = progress.processed.load(Ordering::Relaxed);
        println!(
            "PoE 2 baseline={baseline:?}, inspect={inspect:?}, lock={lock:?}, files={}, changed={}, \
             reused={reused}, reused_bytes={bytes}, locks={}, hashed_bytes={hashed}",
            latest.len(), changed.len(), locks.len()
        );
        assert!(locks.is_empty(), "Unchanged files must not hold locks");
        drop(locks);
        assert_eq!(hashed, 0);
        assert!(bytes > 140_000_000_000);
        changed.sort_unstable();
        assert_eq!(
            changed,
            ["PathOfExileSteam.exe", "PathOfExile_x64Steam.exe"]
        );
    }
}
