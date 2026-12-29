//! Discover game manifests, not executable files. A remembered folder is a hint,
//! never evidence that the current player owns any of the games it contains.
use super::*;
use crate::install::is_local_folder;
use std::{
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

const MAX_ROOTS: usize = 128;
const MAX_INDEX: u64 = 256 * 1024;
const MAX_MANIFEST: u64 = 4 * 1024 * 1024;

fn text(path: &Path, limit: u64) -> Option<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || meta.len() > limit
    {
        return None;
    }
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= limit).then_some(text)
}

pub(in crate::library) fn manifest(path: &Path) -> Option<String> {
    text(path, MAX_MANIFEST)
}

pub(in crate::library) fn manifests(root: &Path) -> impl Iterator<Item = (u32, PathBuf)> {
    entries(&root.join("steamapps")).filter_map(|entry| {
        let name = entry.file_name().to_str()?.to_ascii_lowercase();
        let id = name
            .strip_prefix("appmanifest_")?
            .strip_suffix(".acf")?
            .parse::<u32>()
            .ok()?;
        if id == 0 || name != format!("appmanifest_{id}.acf") {
            return None;
        }
        // Windows already returned these attributes with the directory entry.
        // text() checks the open handle again before reading a manifest.
        let meta = entry.metadata().ok()?;
        (meta.is_file()
            && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && meta.len() <= MAX_MANIFEST)
            .then(|| (id, entry.path()))
    })
}

// Drive letters can be reassigned. Keep the identity of steamapps itself,
// never a cached list of games, a command line or any account details.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Library {
    root: PathBuf,
    volume: u32,
    file: u64,
}

impl Library {
    fn identify(root: &Path) -> Option<Self> {
        let (volume, file) = folder_id(&root.join("steamapps"))?;
        Some(Self {
            root: root.to_owned(),
            volume,
            file,
        })
    }

    fn matches(&self, root: &Path) -> bool {
        folder_id(&root.join("steamapps")) == Some((self.volume, self.file))
    }

    // Windows may give a reconnected disk a different drive letter. Try only
    // the same path on known local disks and require the original directory ID.
    fn locate(&self, disks: &[&Path], budget: &mut usize) -> Option<PathBuf> {
        if self.matches(&self.root) {
            return Some(self.root.clone());
        }
        let mut parts = self.root.components();
        let (Some(Component::Prefix(prefix)), Some(Component::RootDir)) =
            (parts.next(), parts.next())
        else {
            return None;
        };
        let tail = parts.as_path();
        if !matches!(prefix.kind(), Prefix::Disk(_))
            || !tail.components().all(|p| matches!(p, Component::Normal(_)))
        {
            return None;
        }
        for disk in disks {
            let candidate = disk.join(tail);
            if candidate == self.root {
                continue;
            }
            *budget = budget.checked_sub(1)?;
            if self.matches(&candidate) {
                return Some(candidate);
            }
        }
        None
    }
}

fn history(path: &Path) -> Vec<Library> {
    path.parent()
        .filter(|dir| is_local_folder(dir))
        .and_then(|_| text(path, MAX_INDEX))
        .and_then(|s| serde_json::from_str::<Vec<Library>>(&s).ok())
        .filter(|entries| entries.len() <= MAX_ROOTS)
        .unwrap_or_default()
}

fn key(root: &Path) -> String {
    root.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

pub(super) fn remember(path: &Path, verified: &[&Path]) {
    if verified.is_empty() {
        return;
    }
    let previous = history(path);
    let mut seen = HashSet::new();
    let mut identities = HashSet::new();
    let mut next: Vec<_> = verified
        .iter()
        .filter_map(|root| Library::identify(root))
        .filter(|lib| seen.insert(key(&lib.root)) && identities.insert((lib.volume, lib.file)))
        .take(MAX_ROOTS)
        .collect();
    // Keep unavailable volumes so a disconnected drive can be restored later.
    next.extend(
        previous
            .iter()
            .filter(|lib| seen.insert(key(&lib.root)) && identities.insert((lib.volume, lib.file)))
            .take(MAX_ROOTS - next.len())
            .cloned(),
    );
    if next != previous {
        if let Ok(bytes) = serde_json::to_vec(&next) {
            if bytes.len() as u64 <= MAX_INDEX {
                let _ = crate::install::write_metadata(path, &bytes);
            }
        }
    }
}

pub(in crate::library) fn libraries(source: &Sources) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |root: &Path| {
        if roots.len() < MAX_ROOTS
            && seen.len() < MAX_ROOTS * 2
            && root.is_absolute()
            && seen.insert(key(root))
            && is_local_folder(&root.join("steamapps"))
        {
            roots.push(root.to_owned());
        }
    };
    add(&source.steam);
    for subdir in ["steamapps", "config"] {
        let dir = source.steam.join(subdir);
        if !is_local_folder(&dir) {
            continue;
        }
        if let Some(data) = text(&dir.join("libraryfolders.vdf"), MAX_MANIFEST) {
            visit(&data, |parents, k, v| {
                if parents
                    .first()
                    .is_some_and(|s| s.eq_ignore_ascii_case("libraryfolders"))
                    && ((parents.len() == 2 && k.eq_ignore_ascii_case("path"))
                        || (parents.len() == 1 && k.parse::<u32>().is_ok()))
                {
                    add(Path::new(&v.replace("\\\\", "\\")));
                }
            });
        }
    }
    // discovery::roots supplies exactly one "Games" entry per fixed disk.
    let disks: Vec<_> = source
        .roots
        .iter()
        .filter(|games| {
            games
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("Games"))
        })
        .filter_map(|games| games.parent())
        .collect();
    if let Some(path) = &source.steam_history {
        // The transfer tracker polls this path, even with many offline disks.
        let mut budget = MAX_ROOTS * 2;
        for saved in history(path) {
            if let Some(current) = saved.locate(&disks, &mut budget) {
                add(&current);
            }
        }
    }
    // Only probe the known locations, never walk the drive or its subfolders.
    for &disk in &disks {
        for name in [
            "SteamLibrary",
            "Steam",
            r"Games\SteamLibrary",
            r"Games\Steam",
            r"Program Files (x86)\Steam",
            r"Program Files\Steam",
        ] {
            add(&disk.join(name));
        }
        add(disk);
    }
    // A games folder can itself be the library. Keep these fallbacks after
    // the established locations on every disk so the selected copy stays put.
    for disk in disks {
        add(&disk.join("Games"));
        add(&disk.join("Игры"));
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clientless(root: &Path) -> Sources {
        Sources {
            roots: vec![root.join("Games")],
            steam: root.join("removed"),
            steam_history: Some(root.join("history.json")),
            active: 0,
            epic: root.join("egl"),
            classic: root.join("classic"),
        }
    }

    fn game(root: &Path, title: &str, flags: u32, done: u64) {
        let apps = root.join("steamapps");
        fs::create_dir_all(apps.join("common/Test")).unwrap();
        fs::write(
            apps.join("appmanifest_99887766.acf"),
            format!(
                r#""AppState"
{{
    "appid" "99887766"
    "name" "{title}"
    "installdir" "Test"
    "StateFlags" "{flags}"
    "BytesToDownload" "100"
    "BytesDownloaded" "{done}"
}}"#
            ),
        )
        .unwrap();
    }

    fn check_copy(sources: &Sources, root: &Path) {
        let report = sources.collect_for(None, false);
        let dirs: Vec<_> = report
            .games
            .iter()
            .flat_map(|g| &g.sources)
            .filter(|s| s.target == Target::Steam(99887766))
            .map(|s| s.dir.clone())
            .collect();
        assert_eq!(dirs, [root.join("steamapps/common/Test")]);
    }

    #[test]
    fn direct_games_roots_are_fallbacks_on_each_disk_without_steam() {
        for name in ["Games", "Игры"] {
            let temp = tempfile::tempdir().unwrap();
            let disk = temp.path();
            let mut sources = clientless(disk);
            let other = disk.join("second");
            sources.roots.push(other.join("Games"));
            let direct = disk.join(name);
            game(&direct, "Direct", 6, 0);
            assert_eq!(libraries(&sources), [direct.clone()]);
            let mut tracker = downloads::Tracker::default();
            let rows = tracker.snapshot_with(&sources, |_| false);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].phase, downloads::Phase::Update);
            let preferred = other.join("SteamLibrary");
            game(&preferred, "Preferred", 4, 0);
            check_copy(&sources, &preferred);
            assert!(tracker.snapshot_with(&sources, |_| false).is_empty());
        }
    }

    #[test]
    fn remembers_valid_duplicates_without_combining_their_progress() {
        let temp = tempfile::tempdir().unwrap();
        let disk = temp.path();
        let sources = clientless(disk);
        let backup = disk.join("custom/Backup");
        let broken = disk.join("custom/Missing");
        game(&sources.steam, "Primary", 131072 | 6, 40);
        game(&backup, "Backup", 131072 | 6, 30);
        game(&broken, "Missing", 131072 | 6, 10);
        fs::remove_dir(broken.join("steamapps/common/Test")).unwrap();
        fs::write(
            sources.steam.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\"1\" \"{}\"\n\"2\" \"{}\"\n}}",
                backup.display(),
                broken.display()
            ),
        )
        .unwrap();
        check_copy(&sources, &sources.steam);
        let saved = history(sources.steam_history.as_ref().unwrap());
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[1].root, backup);
        let mut tracker = downloads::Tracker::default();
        let rows = tracker.snapshot_with(&sources, |_| true);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].title.as_str(), rows[0].done), ("Primary", 40));

        fs::rename(&sources.steam, disk.join("retired")).unwrap();
        check_copy(&sources, &backup);
        let rows = tracker.snapshot_with(&sources, |_| false);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Backup");
        assert_eq!((rows[0].phase, rows[0].done), (downloads::Phase::Update, 0));
    }

    #[test]
    fn manifest_listing_filters_unusable_entries_and_read_rechecks_the_file() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("steamapps");
        fs::create_dir_all(apps.join("appmanifest_13.acf")).unwrap();
        for name in [
            "appmanifest_0.acf",
            "appmanifest_012.acf",
            "appmanifest_12.acf.tmp",
            "AppManifest_12.ACF",
        ] {
            fs::write(apps.join(name), "fixture").unwrap();
        }
        fs::File::create(apps.join("appmanifest_14.acf"))
            .unwrap()
            .set_len(MAX_MANIFEST + 1)
            .unwrap();
        let listed: Vec<_> = manifests(temp.path()).collect();
        assert_eq!(listed, [(12, apps.join("AppManifest_12.ACF"))]);
        let file = &listed[0].1;
        assert_eq!(manifest(file).as_deref(), Some("fixture"));
        fs::File::create(file)
            .unwrap()
            .set_len(MAX_MANIFEST + 1)
            .unwrap();
        assert!(manifest(file).is_none());
    }

    #[test]
    fn discovers_secondary_program_files_and_disk_root_without_scanning_other_folders() {
        let temp = tempfile::tempdir().unwrap();
        let disk = temp.path();
        let sources = clientless(disk);
        let x86 = disk.join(r"Program Files (x86)\Steam");
        let x64 = disk.join(r"Program Files\Steam");
        for root in [&x86, &x64, &disk.join("random/Steam"), &disk.to_owned()] {
            fs::create_dir_all(root.join("steamapps")).unwrap();
        }
        assert_eq!(libraries(&sources), [x86, x64, disk.to_owned()]);
    }

    #[test]
    fn recovers_a_custom_library_on_a_new_drive_only_by_its_original_identity() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("Мои игры/Старая библиотека");
        // Stand in for a second drive without mounting a volume. Preserve
        // everything after the original drive prefix, including the temp path.
        let disk = temp.path().join("new-drive");
        let tail = old.strip_prefix(old.ancestors().last().unwrap()).unwrap();
        let moved = disk.join(tail);
        let sources = clientless(&disk);
        let cache = sources.steam_history.as_ref().unwrap();
        fs::create_dir_all(old.join("steamapps/common/Test")).unwrap();
        fs::write(
            old.join("steamapps/appmanifest_99887766.acf"),
            r#""AppState"
{
    "appid" "99887766"
    "name" "Test"
    "installdir" "Test"
    "StateFlags" "4"
    "buildid" "17"
}"#,
        )
        .unwrap();
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        remember(cache, &[&old]);
        fs::rename(&old, &moved).unwrap();
        fs::create_dir_all(old.join("steamapps")).unwrap();
        assert_eq!(libraries(&sources), [moved.clone()]);
        let report = sources.collect_for(None, false);
        let copy = report
            .games
            .iter()
            .flat_map(|g| &g.sources)
            .find(|s| s.target == Target::Steam(99887766))
            .unwrap();
        assert_eq!(copy.dir, moved.join("steamapps/common/Test"));
        assert_eq!(installed_metadata(&copy.dir, 99887766).unwrap().0, "17");
        let saved = history(cache);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].root, moved);
        fs::rename(moved.join("steamapps"), moved.join("retired")).unwrap();
        fs::create_dir_all(moved.join("steamapps")).unwrap();
        assert!(libraries(&sources).is_empty());
    }
}
