//! A GOG manifest may supply a working directory for a local executable that
//! DASH already selected. It never supplies a program, arguments or a URL.
use super::{game_exe, same_folder, valid_search_folder};
use crate::install;
use serde_json::Value;
use std::{
    fs::OpenOptions,
    io::Read,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{
        GetLastError, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{
        FindClose, FindFirstFileW, FindNextFileW, FILE_FLAG_OPEN_REPARSE_POINT, WIN32_FIND_DATAW,
    },
};

const MAX_INFOS: usize = 8;
const MAX_TASKS: usize = 64;

struct Search(HANDLE);
impl Drop for Search {
    fn drop(&mut self) {
        unsafe { FindClose(self.0) };
    }
}

// Let Windows filter names. Never enumerate all files in a game's bin folder.
fn manifests(root: &Path, out: &mut Vec<PathBuf>) -> Option<()> {
    let pattern: Vec<_> = root
        .join("goggame-*.info")
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut entry = WIN32_FIND_DATAW::default();
    let handle = unsafe { FindFirstFileW(pattern.as_ptr(), &mut entry) };
    if handle == INVALID_HANDLE_VALUE {
        return (unsafe { GetLastError() } == ERROR_FILE_NOT_FOUND).then_some(());
    }
    let search = Search(handle);
    loop {
        if out.len() >= MAX_INFOS {
            return None;
        }
        let len = entry.cFileName.iter().position(|c| *c == 0)?;
        let name = String::from_utf16(&entry.cFileName[..len]).ok()?;
        let lower = name.to_ascii_lowercase();
        let id = lower.strip_prefix("goggame-")?.strip_suffix(".info")?;
        if id.is_empty() || !id.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        out.push(root.join(name));
        if unsafe { FindNextFileW(search.0, &mut entry) } == 0 {
            return (unsafe { GetLastError() } == ERROR_NO_MORE_FILES).then_some(());
        }
    }
}

fn read_info(path: &Path) -> Option<Value> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let info = install::file_info(&file).ok()?;
    let len = info.nFileSizeLow;
    if info.nNumberOfLinks != 1 || info.nFileSizeHigh != 0 || !(1..=512 * 1024).contains(&len) {
        return None;
    }
    let mut text = String::new();
    if file.take(u64::from(len) + 1).read_to_string(&mut text).ok()? != len as usize {
        return None;
    }
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

pub(crate) fn gog_working_dir(exe: &Path, root: &Path) -> Option<PathBuf> {
    let parent = exe.parent()?;
    if !exe.starts_with(root) || !valid_search_folder(parent) {
        return None;
    }
    game_exe(exe)?;
    // Local shortcuts retain exe.parent(), e.g. Game/bin/x64. An explicit
    // installation root is authoritative. Never search above it or a drive.
    let mut files = Vec::new();
    let limit = if root == parent { 4 } else { 1 };
    for candidate in root
        .ancestors()
        .take(limit)
        .take_while(|p| p.file_name().is_some())
    {
        manifests(candidate, &mut files)?;
    }
    let mut found = None;
    for info in files {
        let base = info.parent()?;
        let data = read_info(&info)?;
        if data
            .get("rootGameId")
            .is_some_and(|id| id != &data["gameId"])
        {
            continue; // DLC
        }
        let id = info.file_stem()?.to_str()?.get("goggame-".len()..)?;
        if let Some(game) = data.get("gameId") {
            if game.as_str() != Some(id)
                && !game.as_u64().is_some_and(|number| number.to_string() == id)
            {
                return None;
            }
        }
        let tasks = data["playTasks"].as_array()?;
        if tasks.len() > MAX_TASKS {
            return None;
        }
        let mut primary = tasks
            .iter()
            .filter(|t| t["isPrimary"] == true || t["isPrimary"] == "true");
        let Some(task) = primary.next() else { continue };
        if primary.next().is_some() {
            return None;
        }
        if task["type"] != "FileTask" {
            continue;
        }
        let declared = base.join(install::relative(task["path"].as_str()?).ok()?);
        if !same_folder(&declared, exe) {
            continue;
        }
        if found.is_some() || task.get("arguments").is_some_and(|v| v != "") {
            return None;
        }
        let dir = match task["workingDir"].as_str()? {
            "." | "./" | ".\\" => base.to_owned(),
            value => base.join(install::relative(value).ok()?),
        };
        if !valid_search_folder(&dir) {
            return None;
        }
        found = Some(dir);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, Value) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Игра");
        let exe = root.join("bin/x64/play.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::create_dir_all(root.join("content/data")).unwrap();
        fs::write(&exe, b"fixture").unwrap();
        let game = json!({
            "gameId": "42", "rootGameId": "42", "name": "Fixture",
            "playTasks": [
                {"isPrimary": false, "type": "URLTask", "path": "https://example.invalid"},
                {"isPrimary": true, "type": "FileTask", "path": "bin/x64/play.exe",
                 "workingDir": "content/data"}
            ]
        });
        (temp, root, exe, game)
    }

    #[test]
    fn gog_working_dir_matches_nested_exe_and_rechecks_before_launch() {
        let (_temp, root, exe, mut game) = fixture();
        let info = root.join("goggame-42.info");
        fs::write(&info, format!("\u{feff}{game}")).unwrap();
        let parent = exe.parent().unwrap();
        let content = root.join("content/data");
        assert_eq!(gog_working_dir(&exe, &root), Some(content.clone()));
        assert_eq!(gog_working_dir(&exe, parent), Some(content));
        let other = parent.join("second.exe");
        fs::write(&other, b"fixture").unwrap();
        assert_eq!(gog_working_dir(&other, parent), None);
        game["playTasks"][1]["workingDir"] = json!(".");
        game["playTasks"][1]["isPrimary"] = json!("true");
        fs::write(&info, game.to_string()).unwrap();
        assert_eq!(gog_working_dir(&exe, parent), Some(root.clone()));
        assert_eq!(gog_working_dir(&exe, &root.join("bin")), None);
        fs::remove_file(info).unwrap();
        assert_eq!(gog_working_dir(&exe, parent), None);
    }

    #[test]
    fn gog_working_dir_rejects_bad_tasks_paths_and_redirection() {
        let (temp, root, exe, game) = fixture();
        let info = root.join("goggame-42.info");
        for (field, value) in [
            ("type", "URLTask"),
            ("path", "https://example.invalid/play.exe"),
            ("path", "bin/../bin/x64/play.exe"),
            ("path", exe.to_str().unwrap()),
            ("arguments", "-run"),
            ("workingDir", ".."),
            ("workingDir", "content/../bin"),
            ("workingDir", r"\\server\share"),
            ("workingDir", root.to_str().unwrap()),
            ("workingDir", "bin/x64/play.exe"),
            ("workingDir", "missing"),
            ("workingDir", "content."),
        ] {
            let mut bad = game.clone();
            bad["playTasks"][1][field] = json!(value);
            fs::write(&info, bad.to_string()).unwrap();
            assert_eq!(gog_working_dir(&exe, &root), None, "{field}={value}");
        }
        let installer = root.join("setup.exe");
        fs::write(&installer, b"fixture").unwrap();
        let mut bad = game.clone();
        bad["playTasks"][1]["path"] = json!("setup.exe");
        fs::write(&info, bad.to_string()).unwrap();
        assert_eq!(gog_working_dir(&installer, &root), None);
        let outside = temp.path().join("outside.info");
        fs::write(&outside, game.to_string()).unwrap();
        fs::remove_file(&info).unwrap();
        fs::hard_link(&outside, &info).unwrap();
        assert_eq!(gog_working_dir(&exe, &root), None);
        let other = temp.path().join("elsewhere");
        fs::create_dir(&other).unwrap();
        if std::os::windows::fs::symlink_dir(&other, root.join("link")).is_ok() {
            fs::remove_file(&info).unwrap();
            let mut bad = game;
            bad["playTasks"][1]["workingDir"] = json!("link");
            fs::write(&info, bad.to_string()).unwrap();
            assert_eq!(gog_working_dir(&exe, &root), None);
        }
    }

    #[test]
    fn gog_working_dir_rejects_ambiguous_or_excessive_manifests() {
        let (_temp, root, exe, mut game) = fixture();
        let info = root.join("goggame-42.info");
        let tasks = game["playTasks"].clone();
        for count in [2, MAX_TASKS + 1] {
            let mut rows = vec![tasks[0].clone(); count];
            rows[0] = tasks[1].clone();
            if count == 2 {
                rows[1] = tasks[1].clone();
            }
            game["playTasks"] = json!(rows);
            fs::write(&info, game.to_string()).unwrap();
            assert_eq!(gog_working_dir(&exe, &root), None);
        }
        game["playTasks"] = tasks;
        fs::write(&info, game.to_string()).unwrap();
        game["gameId"] = json!("43");
        game["rootGameId"] = json!("43");
        let extra = root.join("goggame-43.info");
        fs::write(&extra, game.to_string()).unwrap();
        assert_eq!(gog_working_dir(&exe, &root), None);
        game["rootGameId"] = json!("42");
        fs::write(&extra, game.to_string()).unwrap();
        assert_eq!(gog_working_dir(&exe, &root), Some(root.join("content/data")));
        for i in 0..MAX_INFOS {
            fs::write(root.join(format!("goggame-{i}.info")), game.to_string()).unwrap();
        }
        assert_eq!(gog_working_dir(&exe, &root), None);
    }
}
