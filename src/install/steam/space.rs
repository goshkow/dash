//! Space for temporary Steam and Epic files, independent of compressed CDN bytes.
//! Unchanged files stay in place. Publication renames the staged replacements
//! on the same volume, so it does not require another copy of the game.
use super::{checked, fs, partial_file, Path, Result, DISK_ERROR};
use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
use windows_sys::Win32::Storage::FileSystem::{
    FileCompressionInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_COMPRESSED,
    FILE_ATTRIBUTE_SPARSE_FILE, FILE_COMPRESSION_INFO,
};

const NO_SPACE: &str =
    "Недостаточно места на диске. Для сборки файлов игры может потребоваться больше места, чем для загрузки.";

fn rounded(size: u64) -> u64 {
    size.div_ceil(4096).saturating_mul(4096)
}

fn allocated_bytes(file: &fs::File) -> Option<u64> {
    let mut info = FILE_COMPRESSION_INFO::default();
    // Query the same non-linked file validated by partial_file. A pathname
    // lookup could instead inspect a replacement or a redirected file.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileCompressionInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of::<FILE_COMPRESSION_INFO>() as u32,
        )
    };
    (ok != 0).then_some(())?;
    u64::try_from(info.CompressedFileSize).ok()
}

fn saved_bytes(
    length: u64,
    target: u64,
    attributes: u32,
    allocated: impl FnOnce() -> Option<u64>,
) -> u64 {
    if attributes & (FILE_ATTRIBUTE_SPARSE_FILE | FILE_ATTRIBUTE_COMPRESSED) == 0 {
        // A regular partial already occupies the last cluster. Don't charge
        // its unused tail again on each resume, or credit future truncations.
        return rounded(length.min(target));
    }
    // Holes and compression savings can disappear as the chunks are written.
    // Don't spend a future truncation or assume an unknown allocation exists.
    allocated()
        .unwrap_or_default()
        .min(length)
        .saturating_sub(length.saturating_sub(target))
}

pub(in crate::install) struct Budget<'a> {
    stage: &'a Path,
    partials: bool,
    remaining: Option<u64>,
}

impl<'a> Budget<'a> {
    pub(in crate::install) fn new(stage: &'a Path) -> Self {
        Self {
            stage,
            // Avoid probing every nonexistent file on a clean installation.
            partials: !fs::read_dir(stage).is_ok_and(|mut entries| entries.next().is_none()),
            remaining: None,
        }
    }

    // Called once per changed, mounted path before writing any local ranges.
    pub(in crate::install) fn reserve(&mut self, rel: &Path, size: u64) -> Result<()> {
        let saved = if self.partials {
            match partial_file(&checked(self.stage, rel)?, false)? {
                Some(file) => {
                    let metadata = file.metadata().map_err(|_| DISK_ERROR)?;
                    saved_bytes(metadata.len(), size, metadata.file_attributes(), || {
                        allocated_bytes(&file)
                    })
                }
                None => 0,
            }
        } else {
            0
        };
        let growth = rounded(size).saturating_sub(saved);
        if growth == 0 {
            return Ok(());
        }
        // Take a single snapshot. Charging prior writes against both the
        // current free space and the cumulative plan would count them twice.
        let free = match self.remaining {
            Some(free) => free,
            None => {
                crate::native::capacity(crate::library::drive(self.stage))
                    .ok_or(DISK_ERROR)?
                    .1
                    .saturating_sub(64 * 1024 * 1024)
            }
        };
        self.remaining = Some(free.checked_sub(growth).ok_or(NO_SPACE)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_space_sparse_and_compressed_partials_only_credit_allocated_bytes() {
        const GIB: u64 = 1 << 30;
        for flag in [FILE_ATTRIBUTE_SPARSE_FILE, FILE_ATTRIBUTE_COMPRESSED] {
            assert_eq!(saved_bytes(8 * GIB, 8 * GIB, flag, || Some(GIB)), GIB);
            assert_eq!(saved_bytes(8 * GIB, 6 * GIB, flag, || Some(GIB)), 0);
            assert_eq!(saved_bytes(8 * GIB, 9 * GIB, flag, || None), 0);
            assert_eq!(saved_bytes(8 * GIB, 9 * GIB, flag, || Some(0)), 0);
            assert_eq!(saved_bytes(100, 200, flag, || Some(4096)), 100);
        }
        assert_eq!(saved_bytes(100, 200, 0, || panic!("ordinary file")), 4096);
    }

    #[test]
    fn steam_space_sparse_hole_is_not_a_completed_partial() {
        use windows_sys::Win32::{
            Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED},
            System::IO::DeviceIoControl,
        };
        const FSCTL_SET_SPARSE: u32 = 0x0009_00c4;
        const SIZE: u64 = 8 << 20;
        let stage = tempfile::tempdir().unwrap();
        let rel = Path::new("hole");
        let file = fs::File::create_new(stage.path().join(rel)).unwrap();
        let mut returned = 0;
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_SPARSE,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            let error = std::io::Error::last_os_error();
            if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED)
            ) {
                return; // The test volume does not support sparse files.
            }
            panic!("creating sparse partial failed: {error}");
        }
        file.set_len(SIZE).unwrap();
        drop(file);
        let mut budget = Budget::new(stage.path());
        budget.remaining = Some(0);
        assert_eq!(budget.reserve(rel, SIZE), Err(NO_SPACE));
        assert_eq!(fs::metadata(stage.path().join(rel)).unwrap().len(), SIZE);
    }

    #[test]
    fn steam_space_checks_the_combined_changed_files_before_writing() {
        const GB: u64 = 1_000_000_000;
        let stage = tempfile::tempdir().unwrap();
        let mut budget = Budget::new(stage.path());
        budget.remaining = Some(99 * GB);
        budget.reserve(Path::new("packs/base"), 60 * GB).unwrap();
        assert_eq!(
            budget.reserve(Path::new("packs/extra"), 40 * GB),
            Err(NO_SPACE)
        );
        assert!(fs::read_dir(stage.path()).unwrap().next().is_none());
    }

    #[test]
    fn steam_space_resume_only_needs_growth_and_does_not_spend_future_truncations() {
        let stage = tempfile::tempdir().unwrap();
        fs::write(stage.path().join("partial"), b"abcd").unwrap();
        fs::write(stage.path().join("oversize"), b"untouched").unwrap();
        let mut budget = Budget::new(stage.path());
        budget.remaining = Some(4096);
        budget.reserve(Path::new("partial"), 4097).unwrap();
        assert_eq!(budget.remaining, Some(0));
        budget.reserve(Path::new("oversize"), 3).unwrap();
        budget.reserve(Path::new("empty"), 0).unwrap();
        assert_eq!(budget.reserve(Path::new("other"), 1), Err(NO_SPACE));
        assert_eq!(
            fs::read(stage.path().join("oversize")).unwrap(),
            b"untouched"
        );
    }

    #[test]
    fn steam_space_resumed_files_do_not_pay_for_the_last_cluster_twice() {
        let stage = tempfile::tempdir().unwrap();
        fs::write(stage.path().join("complete"), b"x").unwrap();
        let mut budget = Budget::new(stage.path());
        budget.remaining = Some(4096 + 1);
        budget.reserve(Path::new("complete"), 1).unwrap();
        budget.reserve(Path::new("new"), 1).unwrap();
        assert_eq!(budget.remaining, Some(1));
        assert_eq!(budget.reserve(Path::new("other"), 1), Err(NO_SPACE));
    }

    #[test]
    fn steam_space_rejects_a_shared_partial_even_if_it_would_fit() {
        let dir = tempfile::tempdir().unwrap();
        let stage = dir.path().join("stage");
        fs::create_dir(&stage).unwrap();
        let source = dir.path().join("installed");
        fs::write(&source, b"saved").unwrap();
        fs::hard_link(&source, stage.join("copy")).unwrap();
        let mut budget = Budget::new(&stage);
        budget.remaining = Some(0);
        assert_eq!(
            budget.reserve(Path::new("copy"), 5),
            Err(crate::install::PATH_ERROR)
        );
    }
}
