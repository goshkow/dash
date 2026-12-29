//! Manual cloud exports. Only generated file names reach Windows and ZIP.
//! Original names are opaque strings in save-names.json.
use super::{
    can_copy, PreparedCopy, FOLDER_ERROR, MAX_ARCHIVE_BYTES, MAX_ARCHIVE_FILES, SAVE_ERROR,
};
use crate::install::{discard_open, is_local_folder, rename_open};
use dash_cm::cloud::File;
use serde::Serialize;
use std::{
    fs,
    io::{self, Seek, SeekFrom, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

const INVALID: &str = "Список сохранений изменился. Обновите его и повторите попытку";
const LIMIT: &str = "Для архива нужны от 2 до 512 файлов общим размером до 2 ГиБ";
type Result<T> = std::result::Result<T, &'static str>;

// Pin each directory without FILE_SHARE_DELETE, starting at the drive. A
// renamed folder or junction must never redirect publication or cleanup.
pub(super) fn lock_folder(folder: &Path) -> Result<Vec<fs::File>> {
    if !is_local_folder(folder) {
        return Err(FOLDER_ERROR);
    }
    let mut guards = Vec::new();
    for dir in folder.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if dir.parent().is_none() {
            continue;
        }
        // A metadata-only handle does not participate in Windows share checks.
        let guard = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)
            .map_err(|_| FOLDER_ERROR)?;
        let metadata = guard.metadata().map_err(|_| FOLDER_ERROR)?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(FOLDER_ERROR);
        }
        guards.push(guard);
    }
    Ok(guards)
}

pub(super) struct PendingFile {
    file: fs::File,
    folder: PathBuf,
    _guards: Vec<fs::File>,
    published: bool,
}

impl PendingFile {
    pub(super) fn create(folder: &Path) -> Result<Self> {
        let guards = lock_folder(folder)?;
        // Use tempfile solely to generate a unique name. An automatic path-based
        // unlink could delete another file if the original name was reused.
        let file = tempfile::Builder::new()
            .prefix(".dash-cloud-")
            .rand_bytes(16)
            .disable_cleanup(true)
            .make_in(folder, |path| {
                fs::OpenOptions::new()
                    .create_new(true)
                    .read(true)
                    .write(true)
                    .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
                    .share_mode(0)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(path)
            })
            .map_err(|_| SAVE_ERROR)?
            .into_file();
        Ok(Self {
            file,
            folder: folder.to_owned(),
            _guards: guards,
            published: false,
        })
    }

    pub(super) fn prepare(
        self,
        app: Option<u32>,
        stamp: u64,
        archive: bool,
    ) -> Result<PreparedCopy> {
        let service = match app {
            Some(0) => return Err(SAVE_ERROR),
            Some(id) => id.to_string(),
            None => "Epic".to_owned(),
        };
        self.file.sync_all().map_err(|_| SAVE_ERROR)?;
        let extension = if archive { "zip" } else { "sav" };
        for index in 1..=999 {
            let name = format!("DASH-{service}-{stamp}-{index}.{extension}");
            match fs::symlink_metadata(self.folder.join(&name)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Ok(PreparedCopy { temp: self, name });
                }
                Ok(_) => continue,
                Err(_) => return Err(SAVE_ERROR),
            }
        }
        Err(SAVE_ERROR)
    }

    pub(super) fn publish(mut self, name: &str) -> Result<()> {
        if !is_local_folder(&self.folder)
            || !name.starts_with("DASH-")
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.'))
        {
            return Err(FOLDER_ERROR);
        }
        rename_open(&self.file, &self.folder.join(name)).map_err(|_| SAVE_ERROR)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        if !self.published {
            let _ = discard_open(&self.file);
        }
    }
}

impl Write for PendingFile {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.file.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Seek for PendingFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

#[derive(Serialize)]
#[serde(tag = "store", rename_all = "lowercase")]
enum Game {
    Steam { app_id: u32 },
    Epic { title: String },
}

#[derive(Serialize)]
struct Entry {
    archive_name: String,
    original_name: String,
    size: u64,
    mtime: u64,
}

#[derive(Serialize)]
struct Index {
    version: u8,
    game: Game,
    files: Vec<Entry>,
}

pub(super) struct ArchiveWriter {
    zip: Option<ZipWriter<PendingFile>>,
    index: Index,
    stamp: u64,
    total: u64,
}

fn entry(zip: &mut ZipWriter<PendingFile>, name: &str, data: &[u8]) -> Result<()> {
    // Store verbatim. Bound memory to the current save and the small index,
    // with no recompression of game-specific binary formats.
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .unix_permissions(0o600);
    zip.start_file(name, options).map_err(|_| SAVE_ERROR)?;
    zip.write_all(data).map_err(|_| SAVE_ERROR)
}

impl ArchiveWriter {
    pub(super) fn new(folder: &Path, app: Option<u32>, title: &str, stamp: u64) -> Result<Self> {
        let game = match app {
            Some(0) => return Err(INVALID),
            Some(app_id) => Game::Steam { app_id },
            None if title.trim().is_empty()
                || title.len() > 1024
                || title.chars().any(char::is_control) =>
            {
                return Err(INVALID);
            }
            None => Game::Epic {
                title: title.to_owned(),
            },
        };
        Ok(Self {
            zip: Some(ZipWriter::new(PendingFile::create(folder)?)),
            index: Index {
                version: 1,
                game,
                files: Vec::new(),
            },
            stamp,
            total: 0,
        })
    }

    pub(super) fn append(&mut self, file: &File, data: &[u8]) -> Result<()> {
        // Any failure poisons the batch, including failure after a partial write.
        let mut zip = self.zip.take().ok_or(INVALID)?;
        let files = &mut self.index.files;
        let size = data.len() as u64;
        if !can_copy(file)
            || file.bytes != Some(size)
            || file.name.len() > 4096
            || file.name.trim().is_empty()
            || file.name.chars().any(char::is_control)
            || files.iter().any(|e| e.original_name == file.name)
        {
            return Err(INVALID);
        }
        if files.len() >= MAX_ARCHIVE_FILES
            || self.total.checked_add(size).ok_or(LIMIT)? > MAX_ARCHIVE_BYTES
        {
            return Err(LIMIT);
        }
        let archive_name = format!("{:04}.sav", files.len() + 1);
        entry(&mut zip, &archive_name, data)?;
        files.push(Entry {
            archive_name,
            original_name: file.name.clone(),
            size,
            mtime: file.modified.ok_or(INVALID)?,
        });
        self.total += size;
        self.zip = Some(zip);
        Ok(())
    }

    pub(super) fn finish(self) -> Result<PreparedCopy> {
        let mut zip = self.zip.ok_or(INVALID)?;
        if !(2..=MAX_ARCHIVE_FILES).contains(&self.index.files.len()) {
            return Err(LIMIT);
        }
        let index = serde_json::to_vec_pretty(&self.index).map_err(|_| SAVE_ERROR)?;
        entry(&mut zip, "save-names.json", &index)?;
        let app = match self.index.game {
            Game::Steam { app_id } => Some(app_id),
            Game::Epic { .. } => None,
        };
        zip.finish()
            .map_err(|_| SAVE_ERROR)?
            .prepare(app, self.stamp, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Read;

    fn row(name: &str, size: u64) -> File {
        File {
            name: name.into(),
            modified: Some(456),
            bytes: Some(size),
        }
    }

    fn two(folder: &Path, app: Option<u32>, title: &str) -> ArchiveWriter {
        let mut writer = ArchiveWriter::new(folder, app, title, 123).unwrap();
        writer
            .append(&row("../../save-names.json", 3), b"one")
            .unwrap();
        writer
            .append(&row(r"C:\user\slot.exe", 2), b"\0\xff")
            .unwrap();
        writer
    }

    #[test]
    fn zip_uses_neutral_entries_and_keeps_remote_names_only_in_the_index() {
        fn assert_send<T: Send>() {}
        assert_send::<ArchiveWriter>();
        assert_send::<PreparedCopy>();
        for (app, game, expected) in [
            (
                Some(7),
                json!({"store": "steam", "app_id": 7}),
                "DASH-7-123-1.zip",
            ),
            (
                None,
                json!({"store": "epic", "title": "Сейв / Игра"}),
                "DASH-Epic-123-1.zip",
            ),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let pending = two(folder.path(), app, "Сейв / Игра").finish().unwrap();
            assert!(!folder.path().join(expected).exists());
            assert_eq!(pending.commit().unwrap(), expected);
            let mut reader =
                zip::ZipArchive::new(fs::File::open(folder.path().join(expected)).unwrap())
                    .unwrap();
            assert_eq!(reader.len(), 3);
            for (name, body) in [("0001.sav", b"one".as_slice()), ("0002.sav", b"\0\xff")] {
                let mut data = Vec::new();
                reader
                    .by_name(name)
                    .unwrap()
                    .read_to_end(&mut data)
                    .unwrap();
                assert_eq!(data, body);
            }
            let index: serde_json::Value =
                serde_json::from_reader(reader.by_name("save-names.json").unwrap()).unwrap();
            assert_eq!(
                index,
                json!({
                    "version": 1,
                    "game": game,
                    "files": [
                        {"archive_name": "0001.sav", "original_name": "../../save-names.json", "size": 3, "mtime": 456},
                        {"archive_name": "0002.sav", "original_name": r"C:\user\slot.exe", "size": 2, "mtime": 456}
                    ]
                })
            );
            assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn cancellation_and_competing_exports_never_remove_the_winner() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        let first = two(dir, Some(7), "").finish().unwrap();
        let second = two(dir, Some(7), "").finish().unwrap();
        assert_eq!(first.name, second.name);
        let path = dir.join(first.commit().unwrap());
        let published = fs::read(&path).unwrap();
        assert!(second.commit().is_err());
        let other = two(dir, Some(7), "").finish().unwrap();
        assert_eq!(other.name, "DASH-7-123-2.zip");
        drop(other);
        drop(two(dir, Some(7), ""));
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        assert_eq!(fs::read(path).unwrap(), published);
    }

    #[test]
    fn pending_copy_cannot_be_swapped_or_changed_before_commit() {
        let folder = tempfile::tempdir().unwrap();
        let subfolder = folder.path().join("chosen");
        fs::create_dir(&subfolder).unwrap();
        let dir = subfolder.as_path();
        let prepared = super::super::prepare_copy(dir, Some(7), 12, b"private").unwrap();
        let path = fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
        assert!(fs::rename(dir, folder.path().join("redirected")).is_err());
        assert!(fs::rename(&path, dir.join("displaced")).is_err());
        assert!(fs::write(&path, b"changed").is_err());
        fs::write(dir.join(&prepared.name), b"foreign").unwrap();
        let other = dir.join(&prepared.name);
        assert!(prepared.commit().is_err());
        assert!(!path.exists());
        assert_eq!(fs::read(other).unwrap(), b"foreign");
    }

    #[test]
    fn invalid_or_duplicate_rows_abort_the_entire_batch() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        assert!(ArchiveWriter::new(dir, None, "  ", 1).is_err());
        assert!(ArchiveWriter::new(dir, Some(0), "", 1).is_err());
        assert!(ArchiveWriter::new(&dir.join(".."), None, "Game", 1).is_err());
        for invalid in [
            row("wrong length", 2),
            row("oversized", super::super::MAX_COPY_SIZE + 1),
            row("../../save-names.json", 1),
            row("ignored\0extension", 1),
            row(&"x".repeat(4097), 1),
            File {
                modified: None,
                ..row("no stamp", 1)
            },
        ] {
            let mut writer = two(dir, Some(1), "");
            assert!(writer.append(&invalid, b"x").is_err());
            assert!(writer.finish().is_err());
            assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
        }
    }

    #[test]
    fn enforces_file_count_and_aggregate_size_before_writing() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        let create = || ArchiveWriter::new(dir, Some(1), "", 45).unwrap();
        let mut writer = create();
        writer.append(&row("one", 0), b"").unwrap();
        assert!(writer.finish().is_err());
        let mut writer = create();
        for index in 0..MAX_ARCHIVE_FILES {
            writer.append(&row(&index.to_string(), 0), b"").unwrap();
        }
        assert!(writer.append(&row("overflow", 0), b"").is_err());
        assert!(writer.finish().is_err());
        let mut writer = create();
        // Exercise the exact 2 GiB boundary without allocating a large save.
        writer.total = MAX_ARCHIVE_BYTES - 1;
        writer.append(&row("last", 1), b"x").unwrap();
        assert_eq!(writer.append(&row("extra", 1), b"y"), Err(LIMIT));
        assert!(writer.finish().is_err());
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
    }
}
