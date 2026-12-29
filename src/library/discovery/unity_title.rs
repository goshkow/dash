//! A display hint for an already selected Unity player, never a launch target.
use super::{game_exe, ordinary_file, valid_search_folder};
use std::{fs::OpenOptions, io::Read, os::windows::fs::OpenOptionsExt, path::Path};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

const MAX_BYTES: u32 = 2048;
const MAX_CHARS: usize = 128;

pub(super) fn read(executable: &Path) -> Option<String> {
    let root = executable.parent()?;
    let stem = executable.file_stem()?.to_str()?;
    let data = root.join(format!("{stem}_Data"));
    // Validate the entire directory chain before probing any sibling file.
    if !valid_search_folder(&data) || !ordinary_file(&root.join("UnityPlayer.dll")) {
        return None;
    }
    game_exe(executable)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(data.join("app.info"))
        .ok()?;
    let info = crate::install::file_info(&file).ok()?;
    let len = info.nFileSizeLow;
    if info.nNumberOfLinks != 1 || info.nFileSizeHigh != 0 || !(1..=MAX_BYTES).contains(&len) {
        return None;
    }
    let mut body = String::new();
    let bytes = file
        .take(u64::from(len) + 1)
        .read_to_string(&mut body)
        .ok()?;
    if bytes != len as usize {
        return None;
    }
    title(&body).map(str::to_owned)
}

fn title(body: &str) -> Option<&str> {
    let mut lines = body.strip_prefix('\u{feff}').unwrap_or(body).lines();
    let company = lines.next()?;
    let name = lines.next()?;
    if lines.next().is_some()
        || company.chars().chain(name.chars()).any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                        | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                        | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}'
                )
        })
    {
        return None;
    }
    let name = name.trim();
    (name.chars().count() <= MAX_CHARS
        && name.chars().any(char::is_alphanumeric)
        && !name.contains(['<', '>', '|', '\\', '/']))
    .then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn unity_reads_only_the_selected_player_product() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("DontSneeze.exe");
        let data = tmp.path().join("DontSneeze_Data");
        fs::create_dir(&data).unwrap();
        fs::write(&exe, []).unwrap();
        fs::write(data.join("app.info"), "\u{feff}Studio\r\nDon't Sneeze\r\n").unwrap();
        assert_eq!(read(&exe), None);
        fs::write(tmp.path().join("UnityPlayer.dll"), []).unwrap();
        assert_eq!(read(&exe).as_deref(), Some("Don't Sneeze"));
        assert_eq!(title("Studio\n  Север-17  "), Some("Север-17"));
        let other = tmp.path().join("Another.exe");
        fs::write(&other, []).unwrap();
        assert_eq!(read(&other), None);
        let helper = tmp.path().join("UnityCrashHandler64.exe");
        fs::write(&helper, []).unwrap();
        fs::rename(data, tmp.path().join("UnityCrashHandler64_Data")).unwrap();
        assert_eq!(read(&helper), None);
    }

    #[test]
    fn unity_rejects_malformed_or_unsafe_names() {
        for body in [
            "Studio",
            "Studio\n   ",
            "Studio\nName\ncommand",
            "Studio\n\tName",
            "Studio\nName\0",
            "Studio\nName\u{202e}exe",
            "Studio\nName\u{2067}",
            "Studio\nName\u{2028}extra",
            "Studio\nName\u{200b}",
            "Studio\n<markup>",
            "Studio\n..\\other.exe",
        ] {
            assert_eq!(title(body), None);
        }
        assert!(title(&format!("Studio\n{}", "Я".repeat(MAX_CHARS))).is_some());
        assert!(title(&format!("Studio\n{}", "Я".repeat(MAX_CHARS + 1))).is_none());
    }

    #[test]
    fn unity_rejects_oversized_invalid_or_linked_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("Demo.exe");
        let data = tmp.path().join("Demo_Data");
        fs::create_dir(&data).unwrap();
        fs::write(&exe, []).unwrap();
        fs::write(tmp.path().join("UnityPlayer.dll"), []).unwrap();
        let info = data.join("app.info");
        fs::write(&info, format!("{}\nDemo", "a".repeat(MAX_BYTES as usize))).unwrap();
        assert_eq!(read(&exe), None);
        fs::write(&info, b"Studio\nDemo\xff").unwrap();
        assert_eq!(read(&exe), None);
        fs::write(&info, "Studio\nDemo").unwrap();
        assert_eq!(read(&exe).as_deref(), Some("Demo"));
        fs::hard_link(&info, tmp.path().join("other.info")).unwrap();
        assert_eq!(read(&exe), None);
    }

    #[test]
    fn unity_rejects_redirected_data_or_info() {
        use std::os::windows::fs::{symlink_dir, symlink_file};

        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("Demo.exe");
        let data = tmp.path().join("Demo_Data");
        let other = tmp.path().join("other");
        fs::write(&exe, []).unwrap();
        fs::write(tmp.path().join("UnityPlayer.dll"), []).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(other.join("app.info"), "Studio\nDemo").unwrap();
        match symlink_dir(&other, &data) {
            Ok(()) => assert_eq!(read(&exe), None),
            Err(e) if e.raw_os_error() == Some(1314) => return,
            Err(e) => panic!("test directory link failed: {e}"),
        }
        fs::remove_dir(&data).unwrap();
        fs::create_dir(&data).unwrap();
        symlink_file(other.join("app.info"), data.join("app.info")).unwrap();
        assert_eq!(read(&exe), None);
    }
}
