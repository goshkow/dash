//! Explicit, per-game accessibility commands. Never activate windows, inject keystrokes,
//! modify manifests, stop processes, or use a client-wide Pause button.
use crate::model::Store;
use windows::Win32::{System::Com::*, UI::Accessibility::*};
use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Pause,
    Resume,
    Update,
    Install,
    Cancel,
}
impl Command {
    fn buttons(self) -> &'static [&'static str] {
        match self {
            Self::Pause => &[
                "пауза",
                "приостановить",
                "приостановить загрузку",
                "pause",
                "pause download",
            ],
            Self::Resume => &[
                "возобновить",
                "продолжить",
                "продолжить загрузку",
                "скачать сейчас",
                "загрузить сейчас",
                "resume",
                "resume download",
                "скачать",
                "обновить",
                "обновить сейчас",
                "поставить в начало очереди",
                "оновити",
                "download",
                "move to top",
                "update now",
                "download now",
            ],
            Self::Update => &[
                "обновить",
                "обновить сейчас",
                "скачать сейчас",
                "загрузить сейчас",
                "update",
                "update now",
                "скачать обновление",
                "загрузить обновление",
                "обновить игру",
                "оновити",
                "оновити зараз",
                "download update",
                "скачать",
                "поставить в начало очереди",
                "скачати зараз",
                "завантажити зараз",
                "move to top",
                "download",
                "download now",
            ],
            Self::Install => &["установить", "install", "встановити"],
            Self::Cancel => &[
                "отменить загрузку",
                "отменить скачивание",
                "отменить установку",
                "убрать из очереди",
                "cancel download",
                "cancel installation",
                "cancel install",
                "remove from queue",
                "скасувати завантаження",
                "скасувати встановлення",
            ],
        }
    }
}
fn client(pid: u32, store: Store) -> bool {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut path = [0u16; 1024];
        let mut n = path.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut n);
        CloseHandle(h);
        if ok == 0 {
            return false;
        }
        let exe = String::from_utf16_lossy(&path[..n as usize]).to_lowercase();
        let name = exe.rsplit('\\').next().unwrap_or_default();
        match store {
            Store::Epic => matches!(
                name,
                "epicgameslauncher.exe" | "epicgameslauncher2.exe" | "epicwebhelper.exe"
            ),
            _ => false,
        }
    }
}
pub fn invoke(store: Store, title: &str, command: Command) -> bool {
    use std::os::windows::process::CommandExt;
    if store != Store::Epic || cfg!(any(test, feature = "previews")) {
        return false;
    }
    let Ok(path) = std::env::current_exe() else {
        return false;
    };
    let Ok(mut child) = std::process::Command::new(path)
        .arg("--queue-action")
        .arg("epic")
        .arg(format!("{command:?}"))
        .arg(title)
        .creation_flags(0x08000000)
        .spawn()
    else {
        return false;
    };
    for _ in 0..60 {
        if let Ok(Some(status)) = child.try_wait() {
            crate::native::log(&format!("queue {command:?} result={:?}", status.code()));
            return status.success();
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    crate::native::log("queue worker timed out");
    false
}

pub fn worker() -> bool {
    let mut args = std::env::args().skip(2);
    let store = match args.next().as_deref() {
        Some("epic") => Store::Epic,
        _ => return false,
    };
    let command = match args.next().as_deref() {
        Some("Pause") => Command::Pause,
        Some("Resume") => Command::Resume,
        Some("Update") => Command::Update,
        Some("Install") => Command::Install,
        Some("Cancel") => Command::Cancel,
        _ => return false,
    };
    let Some(title) = args.next() else {
        return false;
    };
    let title = title.as_str();
    if title.trim().is_empty() || store == Store::Local {
        return false;
    }
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return false;
        }
        let result = try_invoke(store, title, command).unwrap_or(false);
        CoUninitialize();
        result
    }
}
unsafe fn try_invoke(store: Store, title: &str, command: Command) -> windows::core::Result<bool> {
    let api: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
    let any = api.CreateTrueCondition()?;
    let desktop = api.GetRootElement()?;
    let windows = desktop.FindAll(TreeScope_Children, &any)?;
    let walker = api.ControlViewWalker()?;
    let title_cond =
        api.CreatePropertyCondition(UIA_NamePropertyId, &windows::core::VARIANT::from(title))?;
    let mut found: Option<IUIAutomationInvokePattern> = None;
    for n in 0..windows.Length()? {
        let Ok(window) = windows.GetElement(n) else {
            continue;
        };
        if !client(window.CurrentProcessId().unwrap_or_default() as u32, store) {
            continue;
        }
        let Ok(matches) = window.FindAll(TreeScope_Descendants, &title_cond) else {
            continue;
        };
        for k in 0..matches.Length()? {
            let mut row = matches.GetElement(k)?;
            for _ in 0..3 {
                let Ok(parent) = walker.GetParentElement(&row) else {
                    break;
                };
                if api.CompareElements(&parent, &window)?.as_bool()
                    || parent.CurrentControlType()? == UIA_DocumentControlTypeId
                {
                    break;
                }
                row = parent;
                let parts = row.FindAll(TreeScope_Descendants, &any)?;
                let len = parts.Length()?;
                if len > 42 {
                    break;
                }
                let mut button = None;
                for j in 0..len {
                    let part = parts.GetElement(j)?;
                    if part.CurrentControlType()? != UIA_ButtonControlTypeId {
                        continue;
                    }
                    let label = part.CurrentName()?.to_string().trim().to_lowercase();
                    if !command.buttons().contains(&label.as_str())
                        || !part.CurrentIsEnabled()?.as_bool()
                    {
                        continue;
                    }
                    if button.is_some() {
                        return Ok(false);
                    }
                    button =
                        Some(part.GetCurrentPatternAs::<IUIAutomationInvokePattern>(
                            UIA_InvokePatternId,
                        )?);
                }
                if button.is_some() {
                    if found.is_some() {
                        return Ok(false);
                    }
                    found = button;
                    break;
                }
            }
        }
    }
    if let Some(action) = found {
        action.Invoke()?;
        return Ok(true);
    }
    Ok(false)
}

// Only select a disk in the Epic
// installer for this game, and leave the final Install action to the user.
fn disk_label(label: &str, letter: char) -> bool {
    if !letter.is_ascii_uppercase() {
        return false;
    }
    let bytes = label.as_bytes();
    bytes.windows(2).enumerate().any(|(i, pair)| {
        pair[0].to_ascii_uppercase() == letter as u8
            && pair[1] == b':'
            && (i == 0 || b" ([".contains(&bytes[i - 1]))
            && (i + 2 == bytes.len() || b" )]\\/".contains(&bytes[i + 2]))
    })
}
#[cfg(not(test))]
pub fn select_disk(store: Store, title: &str, letter: char) -> bool {
    if store != Store::Epic || title.is_empty() {
        return false;
    }
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return false;
        }
        let result = try_disk(store, title, letter).unwrap_or(false);
        CoUninitialize();
        result
    }
}
#[cfg(not(test))]
unsafe fn try_disk(store: Store, title: &str, letter: char) -> windows::core::Result<bool> {
    let api: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
    let any = api.CreateTrueCondition()?;
    let desktop = api.GetRootElement()?;
    let title = title.to_lowercase();
    let walker = api.ControlViewWalker()?;
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(340));
        let windows = desktop.FindAll(TreeScope_Children, &any)?;
        for n in 0..windows.Length()? {
            let Ok(win) = windows.GetElement(n) else {
                continue;
            };
            if !client(win.CurrentProcessId().unwrap_or_default() as u32, store)
                || win.CurrentIsOffscreen()?.as_bool()
            {
                continue;
            }
            let win_name = win.CurrentName()?.to_string().to_lowercase();
            let installer =
                |s: &str| s.contains("установ") || s.contains("install") || s.contains("встанов");
            if !installer(&win_name) && !win_name.contains(&title) {
                continue;
            }
            let parts = win.FindAll(TreeScope_Descendants, &any)?;
            if parts.Length()? > 180 {
                continue;
            }
            let mut matching = win_name.contains(&title);
            let mut installing = installer(&win_name);
            let mut target = None;
            let mut ambiguous = false;
            for k in 0..parts.Length()? {
                let el = parts.GetElement(k)?;
                let name = el.CurrentName()?.to_string();
                let text = name.trim().to_lowercase();
                matching |= text == title;
                installing |= installer(&text);
                if !disk_label(&name, letter) || el.CurrentIsOffscreen()?.as_bool() {
                    continue;
                }
                let mut row = el;
                for _ in 0..3 {
                    if api.CompareElements(&row, &win)?.as_bool() {
                        break;
                    }
                    if let Ok(p) = row.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                        UIA_SelectionItemPatternId,
                    ) {
                        if target.is_some() {
                            ambiguous = true;
                        }
                        target = Some(p);
                        break;
                    }
                    row = walker.GetParentElement(&row)?;
                }
            }
            if matching && installing && !ambiguous {
                if let Some(p) = target {
                    if !p.CurrentIsSelected()?.as_bool() {
                        p.Select()?;
                    }
                    return Ok(p.CurrentIsSelected()?.as_bool());
                }
            }
        }
    }
    Ok(false)
}
#[cfg(test)]
#[test]
fn cancel_targets_only_explicit_download_commands() {
    let labels = Command::Cancel.buttons();
    assert!(labels.contains(&"отменить загрузку"));
    assert!(labels.contains(&"cancel installation"));
    for label in ["отмена", "cancel", "удалить", "uninstall", "cancel all"] {
        assert!(!labels.contains(&label));
    }
    for command in [
        Command::Install,
        Command::Pause,
        Command::Resume,
        Command::Update,
    ] {
        assert!(!command.buttons().iter().any(|label| labels.contains(label)));
    }
}

#[cfg(test)]
#[test]
fn disk_letter_has_boundaries() {
    assert!(disk_label("SSD (D:)", 'D'));
    assert!(disk_label("d:\\SteamLibrary", 'D'));
    assert!(!disk_label("SSD: 1 ТБ", 'D'));
    assert!(!disk_label("C:\\SteamLibrary", 'D'));
}
