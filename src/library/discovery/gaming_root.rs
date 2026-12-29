//! Resolve a registered Windows package to its Xbox installation on disk.
//! Disk manifests supply metadata only. Windows still selects and starts the app.
use super::{
    game_dirs, local_dir, on_fixed_drive, ordinary_dir, ordinary_file, path_key, xbox,
    MAX_CANDIDATES,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

const MARKER_LIMIT: u64 = 64 * 1024;
const MAX_LIBRARIES: usize = 16;

// Gaming Services stores RGBX, a little-endian count and terminated UTF-16LE
// paths relative to this volume. Reject an incomplete or ambiguous marker.
fn marker_paths(bytes: &[u8]) -> Option<Vec<PathBuf>> {
    let data = bytes.strip_prefix(b"RGBX")?;
    let count = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
    if !(1..=MAX_LIBRARIES).contains(&count) || data.len() % 2 != 0 {
        return None;
    }
    let words: Vec<_> = data[4..]
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let mut entries = words.split_inclusive(|&word| word == 0);
    let mut paths = Vec::with_capacity(count);
    for _ in 0..count {
        let name = String::from_utf16(entries.next()?.strip_suffix(&[0])?).ok()?;
        let relative = crate::install::relative(&name).ok()?;
        if relative.components().count() > 64 {
            return None;
        }
        paths.push(relative);
    }
    entries.next().is_none().then_some(paths)
}

fn defaults(roots: &[PathBuf]) -> impl Iterator<Item = &PathBuf> {
    roots.iter().filter(|path| {
        path.file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("XboxGames"))
    })
}

fn read_marker(default: &Path) -> Option<Vec<PathBuf>> {
    let drive = default.parent()?;
    if !on_fixed_drive(default)
        || !drive
            .ancestors()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .all(ordinary_dir)
    {
        return None;
    }
    let marker = drive.join(".GamingRoot");
    if !ordinary_file(&marker) {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(marker)
        .ok()?
        .take(MARKER_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MARKER_LIMIT {
        return None;
    }
    let paths = marker_paths(&bytes)?;
    Some(paths.into_iter().map(|p| drive.join(p)).collect())
}

pub(in crate::library) fn custom_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen: HashSet<_> = roots.iter().map(|p| path_key(p)).collect();
    defaults(roots)
        .filter_map(|root| read_marker(root))
        .flatten()
        .filter(|root| seen.insert(path_key(root)) && local_dir(root))
        .collect()
}

type Package = (String, String);
type Index = HashMap<Package, Option<PathBuf>>;

fn package(name: &str, publisher: &str) -> Option<Package> {
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        || publisher.trim().is_empty()
        || publisher.len() > 8192
    {
        return None;
    }
    Some((name.to_ascii_lowercase(), publisher.to_ascii_lowercase()))
}

fn identity(dir: &Path) -> Option<Package> {
    let mut found = None;
    let mut gdk = false;
    for (name, tag) in [
        ("MicrosoftGame.config", "Game"),
        ("AppxManifest.xml", "Package"),
    ] {
        let path = dir.join(name);
        match path.symlink_metadata() {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return None,
            Ok(_) => {}
        }
        let text = xbox::metadata(&path)?;
        let doc = xbox::document(&text)?;
        let root = doc.root_element();
        if root.tag_name().name() != tag {
            return None;
        }
        if tag == "Game" {
            gdk = true;
        } else if !gdk
            && !root.children().any(|apps| {
                apps.tag_name().name() == "Applications"
                    && apps
                        .children()
                        .any(|app| app.tag_name().name() == "Application")
            })
        {
            return None;
        }
        let mut ids = root
            .children()
            .filter(|n| n.tag_name().name() == "Identity");
        let Some(id) = ids.next() else {
            // Some GDK titles specify their identity only in AppxManifest.
            if tag == "Game" {
                continue;
            }
            return None;
        };
        let current = package(id.attribute("Name")?, id.attribute("Publisher")?)?;
        if ids.next().is_some() || found.as_ref().is_some_and(|old| old != &current) {
            return None;
        }
        found = Some(current);
    }
    found
}

fn index(standard: &[PathBuf]) -> Index {
    let mut libraries = standard.to_vec();
    libraries.extend(custom_roots(standard));
    let mut found = Index::new();
    for title in libraries
        .iter()
        .filter(|p| local_dir(p))
        .flat_map(|p| game_dirs(p))
        .take(MAX_CANDIDATES)
    {
        // Inspect only the two known layouts. Do not follow a Content junction.
        for dir in [title.join("Content"), title] {
            if !ordinary_dir(&dir) {
                continue;
            }
            let Some(key) = identity(&dir) else { continue };
            found
                .entry(key)
                .and_modify(|previous| {
                    if previous
                        .as_deref()
                        .is_some_and(|p| !super::same_folder(p, &dir))
                    {
                        *previous = None;
                    }
                })
                .or_insert(Some(dir));
        }
    }
    found
}

// Build at most one index per package enumeration, only on the first miss
// from WinRT. A subsequent enumeration must observe moves and uninstalls.
pub(super) struct Installs {
    standard: Vec<PathBuf>,
    index: Option<Index>,
}

impl Installs {
    pub(super) fn scan(roots: &[PathBuf]) -> Self {
        Self {
            standard: defaults(roots).cloned().collect(),
            index: None,
        }
    }

    pub(super) fn find(&mut self, name: &str, publisher: &str) -> Option<&Path> {
        let key = package(name, publisher)?;
        let standard = &self.standard;
        self.index
            .get_or_insert_with(|| index(standard))
            .get(&key)?
            .as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(names: &[&str]) -> Vec<u8> {
        let mut bytes = b"RGBX".to_vec();
        bytes.extend((names.len() as u32).to_le_bytes());
        for name in names {
            for word in name.encode_utf16().chain([0]) {
                bytes.extend(word.to_le_bytes());
            }
        }
        bytes
    }

    const ID: &str = r#"<Identity Name="Studio.Game" Publisher="CN=Studio"/>"#;
    const APPS: &str = r#"<Applications><Application Id="Game"/></Applications>"#;

    fn game(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join("MicrosoftGame.config"),
            format!(r#"<Game>{ID}<ExecutableList><Executable Name="Game.exe" Id="Game"/></ExecutableList></Game>"#),
        )
        .unwrap();
    }

    #[test]
    fn xbox_gaming_root_rejects_malformed_or_escaping_paths() {
        for name in [
            "",
            r"\\host\share",
            r"C:\Games",
            r"X:Games",
            r"\Games",
            r"..\Games",
            r"One\..\Two",
            "Games:other",
            "x.",
            "NUL",
            "Apps\0Extra",
        ] {
            assert!(marker_paths(&marker(&[name])).is_none(), "{name:?}");
        }
        let valid = marker(&["XboxGames"]);
        for n in 0..valid.len() {
            assert!(marker_paths(&valid[..n]).is_none());
        }
        for offset in [0, 4, 9] {
            let mut corrupted = valid.clone();
            corrupted[offset] = if offset == 9 { 0xD8 } else { 0 };
            assert!(marker_paths(&corrupted).is_none());
        }
        let mut extra = valid;
        extra.extend([0, 0]);
        assert!(marker_paths(&extra).is_none());
    }

    #[test]
    fn xbox_gaming_root_lazily_resolves_custom_content_and_standard_loose_titles() {
        let temp = tempfile::tempdir().unwrap();
        let drive = temp.path();
        let standard = drive.join("XboxGames");
        let roots = [standard.clone(), drive.join("Games")];
        let mut installs = Installs::scan(&roots);
        assert!(installs.find("", "").is_none() && installs.index.is_none());
        let library = drive.join(r"Игры\Xbox PC");
        let content = library.join(r"Title\Content");
        game(&content);
        fs::write(
            drive.join(".GamingRoot"),
            marker(&[r"Игры\Xbox PC", r"Игры\xbox pc", "XboxGames", "Missing"]),
        )
        .unwrap();
        let other = standard.join("Other");
        fs::create_dir_all(&other).unwrap();
        let manifest = format!(
            r#"<Package xmlns="urn:package"><Identity Name="Studio.Other" Publisher="CN=Other"/>{APPS}</Package>"#
        );
        let utf16: Vec<u8> = std::iter::once(0xfeffu16)
            .chain(manifest.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        fs::write(other.join("AppxManifest.xml"), utf16).unwrap();
        assert_eq!(custom_roots(&roots), [library]);
        assert_eq!(
            installs.find("studio.GAME", "cn=Studio"),
            Some(content.as_path())
        );
        assert_eq!(
            installs.find("Studio.Other", "CN=Other"),
            Some(other.as_path())
        );
        assert!(installs.find("Studio.Game", "CN=Other").is_none());
        // A later scan sees a second copy, but this enumeration stays stable.
        game(&standard.join("Duplicate"));
        assert_eq!(
            installs.find("Studio.Game", "CN=Studio"),
            Some(content.as_path())
        );
        assert!(Installs::scan(&roots)
            .find("Studio.Game", "CN=Studio")
            .is_none());
    }

    #[test]
    fn xbox_gaming_root_cross_checks_manifests_and_skips_non_game_roots() {
        let temp = tempfile::tempdir().unwrap();
        let standard = temp.path().join("XboxGames");
        let unrelated = temp.path().join("Games");
        game(&unrelated.join("NotAnXboxLibrary"));
        game(&standard.join(r"First\Nested\Title"));
        let roots = [standard.clone(), unrelated];
        assert!(Installs::scan(&roots)
            .find("Studio.Game", "CN=Studio")
            .is_none());
        let title = standard.join("Second");
        game(&title);
        let appx = title.join("AppxManifest.xml");
        for body in [
            format!("<Package>{ID}{ID}{APPS}</Package>"),
            format!("<Package>{ID}{APPS}</Package>").replace("CN=Studio", "CN=Other"),
            "<Package><Identity".to_string(),
        ] {
            fs::write(&appx, body).unwrap();
            assert!(identity(&title).is_none());
        }
        fs::write(appx, format!("<Package>{ID}{APPS}</Package>")).unwrap();
        assert_eq!(identity(&title), package("Studio.Game", "CN=Studio"));
        fs::write(title.join("MicrosoftGame.config"), "<Game/>").unwrap();
        assert_eq!(identity(&title), package("Studio.Game", "CN=Studio"));
    }
}
