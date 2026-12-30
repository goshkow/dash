//! Validate the signer from the very same Authenticode verification that
//! accepted the file. The timestamp countersigner is not the publisher.
use std::{
    fs::{File, OpenOptions},
    mem::size_of,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    Security::{
        Cryptography::{
            szOID_COMMON_NAME, szOID_COUNTRY_NAME, szOID_ORGANIZATION_NAME, CertGetNameStringW,
            CERT_CONTEXT, CERT_NAME_ATTR_TYPE,
        },
        WinTrust::*,
    },
    Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ},
};

pub(super) fn open_executable(exe: &Path) -> Option<File> {
    open_image(exe, "steam.exe")
}

pub(super) fn open_service(exe: &Path) -> Option<File> {
    if !exe.parent()?.file_name()?.eq_ignore_ascii_case("bin") {
        return None;
    }
    open_image(exe, "steamservice.exe")
}

fn open_image(exe: &Path, expected: &str) -> Option<File> {
    if !exe.file_name()?.to_str()?.eq_ignore_ascii_case(expected)
        || !crate::install::is_local_folder(exe.parent()?)
    {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(exe)
        .ok()?;
    let info = crate::install::file_info(&file).ok()?;
    (info.nNumberOfLinks == 1 && (info.nFileSizeHigh != 0 || info.nFileSizeLow != 0))
        .then_some(file)
}

pub(super) fn is_valve(exe: &Path, file: &File) -> bool {
    let path: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut subject = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut subject,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_DISABLE_MD2_MD4,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    const CERT_E_CHAINING: i32 = 0x800B_010A_u32 as i32;
    // SAFETY: file, path, subject and state all live through CLOSE. Only zero
    // indicates successful verification. Always free state, including on error.
    unsafe {
        let mut status = WinVerifyTrust(
            INVALID_HANDLE_VALUE,
            &mut action,
            std::ptr::addr_of_mut!(data).cast(),
        );
        if status == CERT_E_CHAINING {
            data.dwStateAction = WTD_STATEACTION_CLOSE;
            WinVerifyTrust(
                INVALID_HANDLE_VALUE,
                &mut action,
                std::ptr::addr_of_mut!(data).cast(),
            );
            // Retry allowing AIA intermediate CA fetch on clean Windows machines.
            data.hWVTStateData = std::ptr::null_mut();
            data.dwStateAction = WTD_STATEACTION_VERIFY;
            data.dwProvFlags = WTD_DISABLE_MD2_MD4;
            status = WinVerifyTrust(
                INVALID_HANDLE_VALUE,
                &mut action,
                std::ptr::addr_of_mut!(data).cast(),
            );
        }
        let trusted = status == 0;
        let accepted = trusted && valve_signer(data.hWVTStateData);
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(
            INVALID_HANDLE_VALUE,
            &mut action,
            std::ptr::addr_of_mut!(data).cast(),
        );
        accepted
    }
}

// SAFETY: the provider owns this chain until WTD_STATEACTION_CLOSE.
unsafe fn valve_signer(state: HANDLE) -> bool {
    if state.is_null() {
        return false;
    }
    unsafe {
        let provider = WTHelperProvDataFromStateData(state);
        if provider.is_null() {
            return false;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() || (*signer).dwError != 0 || (*signer).csCertChain == 0 {
            return false;
        }
        let Some(leaf) = WTHelperGetProvCertFromChain(signer, 0).as_ref() else {
            return false;
        };
        if leaf.pCert.is_null() || leaf.dwError != 0 || leaf.fSelfSigned != 0 || leaf.fTestCert != 0
        {
            return false;
        }
        let is_valve_name = |oid| {
            attribute(leaf.pCert, oid, "Valve Corp.")
                || attribute(leaf.pCert, oid, "Valve Corporation")
        };
        is_valve_name(szOID_COMMON_NAME)
            && is_valve_name(szOID_ORGANIZATION_NAME)
            && attribute(leaf.pCert, szOID_COUNTRY_NAME, "US")
    }
}

// SAFETY: cert belongs to a verified open provider, oid is a NUL-terminated OID.
unsafe fn attribute(cert: *const CERT_CONTEXT, oid: *const u8, value: &str) -> bool {
    let mut name = [0u16; 128];
    let len = unsafe {
        CertGetNameStringW(
            cert,
            CERT_NAME_ATTR_TYPE,
            0,
            oid.cast(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    name.get(..len as usize)
        .is_some_and(|s| s.iter().copied().eq(value.encode_utf16().chain([0])))
}
