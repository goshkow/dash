use super::{library, native, Cx, D};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    time::Duration,
};

const ASSET: &str = "DASH-Setup-x64.exe";

fn version(s: &str) -> Option<[u32; 3]> {
    let mut fields = s.split('.');
    let mut result = [0; 3];
    for n in &mut result {
        let field = fields.next()?;
        if !field.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *n = field.parse().ok()?;
    }
    fields.next().is_none().then_some(result)
}

fn release<'a>(data: &'a Value, current: &str) -> Option<(&'a str, &'a str, u64)> {
    let tag = data["tag_name"].as_str()?;
    if data["draft"] != false
        || data["prerelease"] != false
        || version(tag.strip_prefix('v')?)? <= version(current)?
    {
        return None;
    }
    let asset = data["assets"]
        .as_array()?
        .iter()
        .find(|a| a["name"] == ASSET && a["state"] == "uploaded")?;
    let hash = asset["digest"].as_str()?.strip_prefix("sha256:")?;
    let size = asset["size"].as_u64()?;
    (hash.len() == 64
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
        && (1..=192 * 1024 * 1024).contains(&size))
    .then_some((tag, hash, size))
}

fn prepare() -> Option<Child> {
    let data: Value = serde_json::from_slice(&native::fetch(
        "api.github.com",
        "/repos/goshkow/dash/releases/latest",
        false,
    )?)
    .ok()?;
    let (tag, hash, size) = release(&data, env!("CARGO_PKG_VERSION"))?;
    let dir = library::data_path().join("updates");
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join(ASSET);
    let valid = |bytes: &[u8]| {
        bytes.len() as u64 == size
            && Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                == hash
    };
    // Keep a checked installer across restarts if a game was active.
    if !fs::read(&path).is_ok_and(|bytes| valid(&bytes)) {
        let bytes = native::fetch(
            "github.com",
            &format!("/goshkow/dash/releases/download/{tag}/{ASSET}"),
            false,
        )?;
        if !valid(&bytes) {
            return None;
        }
        let tmp = path.with_extension("part");
        fs::write(&tmp, bytes).ok()?;
        fs::rename(tmp, &path).ok()?;
    }
    let mut child = Command::new(path)
        .arg("--upgrade")
        .arg(std::process::id().to_string())
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let mut ready = [0];
    child.stdout.take()?.read_exact(&mut ready).ok()?;
    (ready == [1]).then_some(child)
}

fn input_idle() -> bool {
    use windows_sys::Win32::{
        System::SystemInformation::GetTickCount,
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    };
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    unsafe { GetLastInputInfo(&mut info) != 0 && GetTickCount().wrapping_sub(info.dwTime) >= 20000 }
}

pub fn watch(cx: &mut Cx) {
    cx.spawn(async move |weak, cx| {
        loop {
            let pending = cx.background_executor().spawn(async { prepare() }).await;
            if let Some(mut pending) = pending {
                // Closing the pipe without a commit byte cancels replacement.
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(15))
                        .await;
                    let Ok(idle) = weak.update(cx, |a, _| {
                        !a.rt.loading
                            && !a.editing
                            && a.popup == D::None
                            && a.rt.playing.is_empty()
                            && a.rt.starting.is_empty()
                            && a.rt.external_epic.is_empty()
                            && a.rt.steam_game == 0
                            && !a.rt.transfer_busy
                            && !a.rt.transfers.iter().any(|t| {
                                !matches!(
                                    t.phase,
                                    library::downloads::Phase::Paused
                                        | library::downloads::Phase::Update
                                )
                            })
                    }) else {
                        return;
                    };
                    if idle && input_idle() {
                        if pending
                            .stdin
                            .take()
                            .is_some_and(|mut pipe| pipe.write_all(&[1]).is_ok())
                        {
                            cx.update(|app| app.quit());
                            return;
                        }
                        break;
                    }
                }
            }
            cx.background_executor()
                .timer(Duration::from_secs(4 * 3600))
                .await;
        }
    })
    .detach();
}

#[test]
fn selects_only_newer_stable_verified_installers() {
    let mut value = serde_json::json!({"tag_name":"v0.3.10","draft":false,"prerelease":false,
        "assets":[{"name":ASSET,"digest":format!("sha256:{}","a".repeat(64)),"state":"uploaded","size":100}]});
    assert!(release(&value, "0.3.9").is_some());
    assert!(release(&value, "0.3.10").is_none());
    assert!(release(&value, "0.4.0").is_none());
    value["prerelease"] = true.into();
    assert!(release(&value, "0.3.9").is_none());
    value["prerelease"] = false.into();
    value["tag_name"] = "v0.4.0-beta".into();
    assert!(release(&value, "0.3.9").is_none());
    value["tag_name"] = "v0.4.0".into();
    value["assets"][0]["digest"] = Value::Null;
    assert!(release(&value, "0.3.9").is_none());
}
