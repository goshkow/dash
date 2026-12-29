//! Shell COM is only used to generate new bytes, never to load or resolve a
//! desktop link. Even inspecting an untrusted link could contact a remote host.
use super::{Result, Ticket};
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows_core::{Interface, HSTRING};
use wv_windows::Win32::{
    System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    },
    UI::Shell::{
        FOLDERID_Desktop, IShellLinkW, SHChangeNotify, SHGetKnownFolderPath, ShellLink,
        KF_FLAG_DONT_VERIFY, SHCNE_CREATE, SHCNE_UPDATEITEM, SHCNF_PATHW,
    },
};

const SHELL: &str = "Windows не удалось создать ярлык. Проверьте доступ к рабочему столу.";

pub(super) struct Apartment;

impl Apartment {
    pub(super) fn open() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                .ok()
                .map_err(|_| SHELL)?;
        }
        Ok(Self)
    }

    pub(super) fn generate(
        &self,
        root: &Path,
        exe: &Path,
        ticket: Ticket,
        icon: &Path,
    ) -> Result<Vec<u8>> {
        let temp = tempfile::tempdir_in(root).map_err(|_| SHELL)?;
        let output = temp.path().join("game.lnk");
        let dir = exe.parent().ok_or(SHELL)?;
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|_| SHELL)?;
            link.SetPath(&HSTRING::from(exe)).map_err(|_| SHELL)?;
            link.SetWorkingDirectory(&HSTRING::from(dir))
                .map_err(|_| SHELL)?;
            link.SetArguments(&HSTRING::from(ticket.arguments()))
                .map_err(|_| SHELL)?;
            link.SetDescription(&HSTRING::from("Запустить игру через DASH"))
                .map_err(|_| SHELL)?;
            link.SetIconLocation(&HSTRING::from(icon), 0)
                .map_err(|_| SHELL)?;
            let persist: IPersistFile = link.cast().map_err(|_| SHELL)?;
            persist
                .Save(&HSTRING::from(output.as_path()), false)
                .map_err(|_| SHELL)?;
        }
        std::fs::read(output).map_err(|_| SHELL)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub(super) fn desktop() -> Result<PathBuf> {
    unsafe {
        let name = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DONT_VERIFY, None)
            .map_err(|_| SHELL)?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0.cast()));
        Ok(path)
    }
}

pub(super) fn notify(path: &Path, created: bool) {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let event = if created {
        SHCNE_CREATE
    } else {
        SHCNE_UPDATEITEM
    };
    unsafe { SHChangeNotify(event, SHCNF_PATHW, Some(wide.as_ptr().cast()), None) }
}
