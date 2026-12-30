//! The GNU SDK normally imports WebView2Loader.dll at process startup.
//! Keep standalone DASH usable even on machines without a WebView runtime.
use std::{
    ffi::c_void,
    fs,
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    sync::Mutex,
};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler as Callback;
use windows_core::{Interface, HRESULT, HSTRING};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ},
    System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
};

#[cfg(not(target_arch = "x86_64"))]
compile_error!("The bundled WebView2 loader requires Windows x64");

const IMAGE: &[u8] = include_bytes!("../../../vendor/webview2-x64/WebView2Loader.dll");
type Create =
    unsafe extern "system" fn(*const u16, *const u16, *mut c_void, *mut c_void) -> HRESULT;

fn checked_file(dir: &Path) -> std::io::Result<(std::path::PathBuf, fs::File)> {
    let path = dir.join("WebView2Loader.dll");
    if !path.try_exists()? {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(IMAGE)?;
        tmp.as_file_mut().sync_all()?;
        if let Err(e) = tmp.persist_noclobber(&path) {
            if e.error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(e.error);
            }
        }
    }
    let mut file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() != IMAGE.len() as u64 {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; IMAGE.len()];
    file.read_exact(&mut bytes)?;
    if bytes != IMAGE {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok((path, file))
}

fn load() -> Option<Create> {
    // Resolve only the embedded Microsoft redistributable, never a library
    // provided by the working directory or search path. Pin it until loaded.
    let folder = crate::library::data_path()
        .join("runtime")
        .join("WebView2-1.0.3800.47-x64");
    fs::create_dir_all(&folder).ok()?;
    let (path, _pin) = checked_file(&folder.canonicalize().ok()?).ok()?;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        // Keep this module mapped for any outstanding COM callbacks.
        let module = LoadLibraryExW(
            path.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if module.is_null() {
            return None;
        }
        let Some(entry) = GetProcAddress(
            module,
            c"CreateCoreWebView2EnvironmentWithOptions".as_ptr().cast(),
        ) else {
            windows_sys::Win32::Foundation::FreeLibrary(module);
            return None;
        };
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            Create,
        >(entry))
    }
}

// A transient sharing violation must not disable every WebView until restart.
// Serialize loading, but release the lock before invoking any COM callbacks.
fn cached<T: Copy>(slot: &Mutex<Option<T>>, load: impl FnOnce() -> Option<T>) -> Option<T> {
    let mut entry = slot.lock().ok()?;
    if entry.is_none() {
        *entry = load();
    }
    *entry
}

type Options = webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2EnvironmentOptions;

pub(super) fn create(folder: &HSTRING, callback: &Callback) -> windows_core::Result<()> {
    environment(folder, None, callback)
}
pub(crate) fn create_with_options(
    folder: &HSTRING,
    options: &Options,
    callback: &Callback,
) -> windows_core::Result<()> {
    environment(folder, Some(options), callback)
}
fn environment(
    folder: &HSTRING,
    options: Option<&Options>,
    callback: &Callback,
) -> windows_core::Result<()> {
    static CREATE: Mutex<Option<Create>> = Mutex::new(None);
    let create = cached(&CREATE, load)
        .ok_or_else(|| windows_core::Error::from_hresult(HRESULT(0x80004005u32 as i32)))?;
    unsafe {
        create(
            std::ptr::null(),
            folder.as_ptr(),
            options.map_or(std::ptr::null_mut(), Interface::as_raw),
            callback.as_raw(),
        )
        .ok()
    }
}

#[test]
fn temporary_loader_failure_allows_retry_and_success_is_cached() {
    let slot = Mutex::new(None);
    assert_eq!(cached(&slot, || None), None);
    assert_eq!(cached(&slot, || Some(1)), Some(1));
    assert_eq!(cached(&slot, || panic!("already loaded")), Some(1));
}

#[test]
fn rejects_an_unexpected_or_substituted_loader() {
    let dir = tempfile::tempdir().unwrap();
    let (path, pin) = checked_file(dir.path()).unwrap();
    assert!(fs::write(&path, b"replaced").is_err());
    drop(pin);
    let mut changed = IMAGE.to_vec();
    changed[0] ^= 1;
    fs::write(&path, changed).unwrap();
    assert!(checked_file(dir.path()).is_err());
}
