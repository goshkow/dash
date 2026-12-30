//! Valve's updater consumes the original archive names. The plain ZIP and
//! the VZ representation have different sizes and different digests.
use super::*;
use keyvalues_parser::{Obj, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

fn one<'a>(obj: &'a Obj<'_>, key: &str) -> Result<Option<&'a Value<'a>>, &'static str> {
    let mut values = obj
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(key))
        .flat_map(|(_, values)| values);
    let first = values.next();
    if values.next().is_some() {
        return Err(MANIFEST_FAILED);
    }
    Ok(first)
}

fn selected<'a>(obj: &'a Obj<'_>, name: &str) -> Result<&'a Obj<'a>, &'static str> {
    let sub = if name.eq_ignore_ascii_case("steam_win64") {
        one(obj, "steamrow")?
    } else {
        let win10 = one(obj, "win10")?;
        win10.or(one(obj, "win7-64")?)
    };
    sub.map_or(Ok(obj), |value| value.get_obj().ok_or(MANIFEST_FAILED))
}

fn archive_stem(name: &str, vz: bool) -> Result<&str, &'static str> {
    let marker = if vz { ".zip.vz." } else { ".zip." };
    let (stem, hash) = name.split_once(marker).ok_or(MANIFEST_FAILED)?;
    if !valid_package_file(name)
        || crate::install::relative(name).is_err()
        || !stem
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !stem
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        || hash.len() != 40
        || !hash.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(MANIFEST_FAILED);
    }
    Ok(stem)
}

pub(super) fn archive_name(name: &str) -> bool {
    archive_stem(name, false).is_ok()
        || name.rsplit_once('_').is_some_and(|(archive, suffix)| {
            archive_stem(archive, true).is_ok()
                && suffix.parse::<u64>().is_ok_and(|size| {
                    (1..=MAX_PACKAGE_BYTES).contains(&size) && size.to_string() == suffix
                })
        })
}

pub(super) fn packages(raw: &str) -> Result<(String, Vec<Package>), &'static str> {
    let (version, mut packages) = parse_manifest(raw)?;
    // Reopen only the parsing view. Never serialize or edit Valve's signed text.
    let text = raw.trim_start_matches('\u{feff}').trim_end_matches('\0');
    let document = format!("\"manifest\"\n{{\n{text}\n}}\n");
    let kv = keyvalues_parser::parse(&document).map_err(|_| MANIFEST_FAILED)?;
    let root = one(kv.value.get_obj().ok_or(MANIFEST_FAILED)?, "win64")?
        .and_then(|v| v.get_obj())
        .ok_or(MANIFEST_FAILED)?;
    let mut entries = root
        .iter()
        .filter_map(|(name, values)| Some((name.as_ref(), values.first()?.get_obj()?)));
    let mut names = std::collections::HashSet::new();
    for package in &mut packages {
        let (name, obj) = entries.next().ok_or(MANIFEST_FAILED)?;
        let chosen = selected(obj, name)?;
        if parse_package_obj(name, chosen)? != *package
            || one(chosen, "file")?.and_then(|v| v.get_str()) != Some(package.file.as_str())
        {
            return Err(MANIFEST_FAILED);
        }
        let stem = archive_stem(&package.file, false)?;
        match (one(chosen, "zipvz")?, one(chosen, "sha2vz")?) {
            (None, None) => {}
            (Some(file), Some(sha)) => {
                let file = file.get_str().ok_or(MANIFEST_FAILED)?;
                let sha = sha.get_str().ok_or(MANIFEST_FAILED)?;
                let (archive, suffix) = file.rsplit_once('_').ok_or(MANIFEST_FAILED)?;
                let size = suffix.parse::<u64>().map_err(|_| MANIFEST_FAILED)?;
                if !valid_package_file(file)
                    || archive_stem(archive, true)? != stem
                    || size == 0
                    || size > MAX_PACKAGE_BYTES
                    || size.to_string() != suffix
                    || !valid_sha256(sha)
                {
                    return Err(MANIFEST_FAILED);
                }
                package.file = file.to_owned();
                package.sha256 = sha.to_ascii_lowercase();
                package.size = size;
            }
            _ => return Err(MANIFEST_FAILED),
        }
        if !names.insert(package.file.to_ascii_lowercase()) {
            return Err(MANIFEST_FAILED);
        }
    }
    if entries.next().is_some() {
        return Err(MANIFEST_FAILED);
    }
    Ok((version, packages))
}

// Unlike the flat receipt this also retains files hidden by a later archive.
// If the later package drops a file, its predecessor can supply it again.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Index {
    manifest: String,
    files: BTreeMap<String, Vec<ExtractedEntry>>,
}

// An older installation can predate directory bindings. Reconstruct only
// the private receipt from its own index, never a new installation plan.
pub(super) fn publication_index(dir: &Path, index_only: bool) -> bool {
    let Some(index) = read_metadata(&dir.join(INDEX), MAX_INSTALLED_BYTES)
        .and_then(|text| serde_json::from_str::<Index>(&text).ok())
    else {
        return false;
    };
    if !valid_sha256(&index.manifest) {
        return false;
    }
    let entries: Vec<_> = index.files.into_values().flatten().collect();
    if !CORE_IMAGES.iter().all(|name| {
        entries.iter().any(|e| e.size > 0 && e.rel_path.eq_ignore_ascii_case(name))
    }) {
        return false;
    }
    // The independently bound directory can retain its original index
    // after a Valve update removes the private flat receipt.
    if index_only {
        return true;
    }
    let expected = receipt_for_digest(&index.manifest, &entries);
    read_metadata(&dir.join(RECEIPT), MAX_INSTALLED_BYTES).as_deref() == Some(expected.as_str())
}

impl Index {
    fn read(dir: &Path, raw: &str, old: &[Package], entries: &[ExtractedEntry]) -> Option<Self> {
        let text = read_metadata(&dir.join(INDEX), MAX_INSTALLED_BYTES)?;
        let index: Self = serde_json::from_str(&text).ok()?;
        if index.manifest != hex_lower(&Sha256::digest(raw.as_bytes()))
            || index.files.len() != old.len()
        {
            return None;
        }
        let mut recorded = Vec::new();
        for package in old {
            recorded.extend_from_slice(index.files.get(&package.name)?);
        }
        (format_receipt(raw, &recorded) == format_receipt(raw, entries)).then_some(index)
    }
}

pub(super) struct Plan {
    dirty: HashSet<String>,
    index: Index,
    // Older DASH and native Valve installations only have a combined file list.
    inherited: Vec<ExtractedEntry>,
    // Track previous published files for obsolete-file cleanup when retiring
    // renamed/removed binaries from newer Valve manifests.
    previous_files: Vec<ExtractedEntry>,
}

impl Plan {
    pub(super) fn new(
        dir: &Path,
        previous: Option<&str>,
        old: &[Package],
        entries: Vec<ExtractedEntry>,
        damaged: &HashSet<String>,
        plain: &[Package],
        transport: &[Package],
    ) -> Self {
        let previous_files = entries.clone();
        let old_wire = previous
            .and_then(|raw| packages(raw).ok())
            .map(|(_, rows)| rows)
            .unwrap_or_default();
        let mut dirty: HashSet<_> = diff_packages(old, plain)
            .into_iter()
            .chain(diff_packages(&old_wire, transport))
            .map(|p| p.name.clone())
            .collect();
        let Some(mut index) = previous.and_then(|raw| Index::read(dir, raw, old, &entries)) else {
            // A flat receipt cannot tell which archive wins a shared path.
            // Only metadata-only upgrades can safely carry it forward. On the
            // first content change reacquire the full map from verified cache
            // and fetch missing archives before touching the live installation.
            if !dirty.is_empty() || !damaged.is_empty() || old != plain {
                dirty.extend(plain.iter().map(|p| p.name.clone()));
            }
            return Self {
                inherited: if dirty.len() == plain.len() {
                    Vec::new()
                } else {
                    entries
                },
                dirty,
                index: Index::default(),
                previous_files,
            };
        };

        let mut owners = HashMap::new();
        for p in old {
            for entry in &index.files[&p.name] {
                if entry.size >= 0 {
                    owners.insert(entry.rel_path.to_lowercase(), &p.name);
                }
            }
        }
        let current: HashSet<_> = plain.iter().map(|p| p.name.as_str()).collect();
        index
            .files
            .retain(|name, _| current.contains(name.as_str()));
        for p in plain {
            if !index.files.contains_key(&p.name) {
                dirty.insert(p.name.clone());
            }
        }
        // Walk from highest to lowest priority. For each path, the first
        // unchanged provider is the only one that might need restoring if
        // a higher package changed, disappeared, or moved earlier in order.
        let mut restore = HashSet::new();
        for p in plain.iter().rev().filter(|p| !dirty.contains(&p.name)) {
            for entry in index.files[&p.name].iter().filter(|e| e.size >= 0) {
                let path = entry.rel_path.to_lowercase();
                if owners
                    .remove(&path)
                    .is_some_and(|last| last != &p.name || damaged.contains(&path))
                {
                    restore.insert(p.name.clone());
                }
            }
        }
        dirty.extend(restore);
        Self {
            dirty,
            index,
            inherited: Vec::new(),
            previous_files,
        }
    }

    pub(super) fn needed(&self, p: &Package) -> bool {
        self.dirty.contains(&p.name)
    }

    pub(super) fn record(&mut self, p: &Package, entries: Vec<ExtractedEntry>) {
        self.index.files.insert(p.name.clone(), entries);
    }

    pub(super) fn finish(
        mut self,
        raw: &str,
        packages: &[Package],
    ) -> Result<Prepared, &'static str> {
        // A runtime update owns the binaries, never a game's per-account data.
        // Filter before both publication and receipt generation so a changed
        // save cannot trigger a repair, even with an older retained index.
        let runtime_entry = |entry: &ExtractedEntry| {
            !is_protected_user_path(Path::new(&entry.rel_path))
        };
        self.inherited.retain(runtime_entry);
        for entries in self.index.files.values_mut() {
            entries.retain(runtime_entry);
        }
        let mut rows: BTreeMap<String, (ExtractedEntry, bool)> = BTreeMap::new();
        let mut old_files: HashSet<String> = HashSet::new();
        let mut old_entries: HashMap<String, ExtractedEntry> = HashMap::new();
        for item in &self.previous_files {
            if item.size >= 0 {
                let key = item.rel_path.to_lowercase();
                old_files.insert(key.clone());
                old_entries.insert(key, item.clone());
            }
        }
        for item in self.inherited {
            let key = item.rel_path.to_lowercase();
            rows.insert(key, (item, false));
        }
        for p in packages {
            let Some(entries) = self.index.files.get(&p.name) else {
                continue;
            };
            let is_dirty = self.dirty.contains(&p.name);
            for e in entries {
                let key = e.rel_path.to_lowercase();
                // Preserve dirty flag for directories so a later clean package
                // listing the same directory cannot clear staged=true.
                let staged = if e.size < 0 {
                    is_dirty || rows.get(&key).is_some_and(|(_, prev)| *prev)
                } else {
                    is_dirty
                };
                rows.insert(key, (e.clone(), staged));
            }
        }
        for name in CORE_IMAGES {
            if !rows.get(name).is_some_and(|(entry, _)| entry.size > 0) {
                return Err(EXTRACT_FAILED);
            }
        }
        let mut writes = Vec::new();
        let mut entries = Vec::with_capacity(rows.len());
        for (key, (entry, staged)) in rows {
            if entry.size >= 0 {
                old_files.remove(&key);
            }
            if staged {
                writes.push((
                    crate::install::relative(&entry.rel_path).map_err(|_| EXTRACT_FAILED)?,
                    entry.size < 0,
                ));
            }
            entries.push(entry);
        }
        let mut obsolete_files = Vec::new();
        for key in old_files {
            if let Some(old) = old_entries.get(&key) {
                if let Ok(rel) = crate::install::relative(&old.rel_path) {
                    if !is_protected_user_path(&rel) {
                        obsolete_files.push(rel);
                    }
                }
            }
        }
        let receipt = format_receipt(raw, &entries);
        let valve_installed = format_valve_installed(&entries);
        let index = if self.index.files.len() == packages.len() {
            self.index.manifest = hex_lower(&Sha256::digest(raw.as_bytes()));
            serde_json::to_vec(&self.index).map_err(|_| DISK_FAILED)?
        } else {
            Vec::new()
        };
        if receipt.len() as u64 > MAX_INSTALLED_BYTES
            || valve_installed.len() as u64 > MAX_INSTALLED_BYTES
            || index.len() as u64 > MAX_INSTALLED_BYTES
        {
            return Err(EXTRACT_FAILED);
        }
        Ok(Prepared {
            writes,
            receipt,
            valve_installed,
            index,
            obsolete_files,
        })
    }
}

fn is_protected_user_path(rel: &Path) -> bool {
    let Some(std::path::Component::Normal(first)) = rel.components().next() else {
        return true;
    };
    let s = first.to_string_lossy();
    matches!(
        s.to_ascii_lowercase().as_str(),
        "config" | "userdata" | "steamapps" | "logs" | "package" | "dumps" | "appcache"
    )
}

pub(super) struct Prepared {
    pub(super) writes: Vec<(PathBuf, bool)>,
    pub(super) receipt: String,
    pub(super) valve_installed: String,
    pub(super) index: Vec<u8>,
    pub(super) obsolete_files: Vec<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(stem: &str, vz: bool) -> String {
        let zip = format!(
            r#""file" "{stem}.zip.{}" "size" "100" "sha2" "{}""#,
            "a".repeat(40),
            "c".repeat(64)
        );
        if !vz {
            return zip;
        }
        format!(
            r#"{zip} "zipvz" "{stem}.zip.vz.{}_72" "sha2vz" "{}""#,
            "b".repeat(40),
            "D".repeat(64)
        )
    }

    fn fixture(row: &str, extra: &str) -> String {
        format!(
            r#""win64" {{ "version" "7" "steam_win64" {{
            "steamchina" {{ "zipvz" "../ignore" }} "steamrow" {{ {row} }}
        }} {extra} }} "kvsign2" {{ "win64" "signed" }} "kvsignatures" {{ "win64" "original" }}"#
        )
    }

    #[test]
    fn valve_cache_uses_selected_vz_and_original_zip_with_manifest_order() {
        let extra = format!(
            r#""bins" {{ "win10" {{ {} }} "win7-64" {{ "zipvz" "bad" }} }}"#,
            fields("bins", false)
        );
        let raw = fixture(&fields("steam_win64_steamrow", true), &extra);
        let (version, found) = packages(&raw).unwrap();
        let (original, mut expected) = parse_manifest(&raw).unwrap();
        let row = expected
            .iter_mut()
            .find(|p| p.name == "steam_win64")
            .unwrap();
        row.file = format!("steam_win64_steamrow.zip.vz.{}_72", "b".repeat(40));
        row.size = 72;
        row.sha256 = "d".repeat(64);
        assert_eq!((version, found), (original, expected));
    }

    #[test]
    fn valve_cache_rejects_ambiguous_names_and_incomplete_vz() {
        let row = fields("steam", true);
        for bad in [
            row.replace("_72", "_0"),
            row.replace("_72", "_536870913"),
            row.replace("_72", "_+72"),
            row.replace("_72", "_72.exe"),
            row.replace("steam.zip.vz", "../steam.zip.vz"),
            row.replace("steam.zip.vz", "other.zip.vz"),
            row.replace("sha2vz", "missing"),
            row.replace("zipvz", "missing"),
            row.replace(&"D".repeat(64), "bad"),
            format!(r#"{row} "SHA2VZ" "{}""#, "e".repeat(64)),
            format!(r#"{row} "ZipVz" "ignored""#),
            fields("NUL", false),
            fields("bad.name", false),
            fields("steam", false).replace(".zip.", ".exe."),
        ] {
            assert_eq!(packages(&fixture(&bad, "")), Err(MANIFEST_FAILED), "{bad}");
        }
        let aliases = format!(r#""other" {{ {} }}"#, fields("STEAM", true));
        assert!(packages(&fixture(&row, &aliases)).is_err());
        assert!(packages(
            &fixture(&row, "").replace(r#""steamrow""#, r#""SteamRow" {} "steamrow""#)
        )
        .is_err());
    }
}
