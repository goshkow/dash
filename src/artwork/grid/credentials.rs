//! One local generic credential, independent of all store sign-ins and DASH preferences.
use super::{Reply, BAD_KEY, MISSING};
use windows_sys::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};
use zeroize::{Zeroize, Zeroizing};

const TARGET: *const u16 = windows_sys::w!("DASH.SteamGridDB.API.v1");
const STORE: &str = "Нет доступа к Диспетчеру учётных данных Windows.";
const MAX_KEY: usize = 2560;

pub(super) fn valid(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b))
}

fn absent() -> bool {
    std::io::Error::last_os_error().raw_os_error() == Some(ERROR_NOT_FOUND as i32)
}

pub(super) fn read() -> Reply<Zeroizing<String>> {
    if cfg!(any(test, feature = "previews")) {
        return Err(MISSING);
    }
    unsafe {
        let mut item = std::ptr::null_mut();
        if CredReadW(TARGET, CRED_TYPE_GENERIC, 0, &mut item) == 0 {
            return Err(if absent() { MISSING } else { STORE });
        }
        // The blob belongs to the single allocation returned by CredReadW.
        // Retain only a temporary zeroizing copy for this operation.
        let size = (*item).CredentialBlobSize as usize;
        let result = if (*item).CredentialBlob.is_null() || size > MAX_KEY {
            Err(BAD_KEY)
        } else {
            let blob = std::slice::from_raw_parts_mut((*item).CredentialBlob, size);
            let key = std::str::from_utf8(blob)
                .ok()
                .filter(|s| valid(s))
                .map(|s| Zeroizing::new(s.to_owned()))
                .ok_or(BAD_KEY);
            blob.zeroize();
            key
        };
        CredFree(item.cast());
        result
    }
}

pub(super) fn save(key: &str) -> Reply<()> {
    if cfg!(any(test, feature = "previews")) {
        return Err(STORE);
    }
    let mut blob = Zeroizing::new(key.as_bytes().to_vec());
    let mut entry = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: TARGET.cast_mut(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        ..Default::default()
    };
    if unsafe { CredWriteW(&mut entry, 0) } == 0 {
        return Err(STORE);
    }
    Ok(())
}

pub(super) fn delete() -> Reply<()> {
    if cfg!(any(test, feature = "previews"))
        || unsafe { CredDeleteW(TARGET, CRED_TYPE_GENERIC, 0) } != 0
        || absent()
    {
        Ok(())
    } else {
        Err("Не удалось удалить ключ SteamGridDB из хранилища Windows.")
    }
}
