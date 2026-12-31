//! Optional Epic Account Services adapter for a registered DASH product.
//! Only explicit user input may open Account Portal. Never use another client's credentials.
use crate::model::{Availability, Contact, Store};
use async_channel::Sender;
use std::{
    cell::Cell,
    collections::HashSet,
    ffi::{c_char, c_void, CStr, CString},
    os::windows::ffi::OsStrExt,
    ptr::null_mut,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::LibraryLoader::*;
type H = *mut c_void;
type S = *const c_char;
type Callback = unsafe extern "C" fn(*const Reply);
type Query = unsafe extern "C" fn(H, *const c_void, H, Callback);
type Interface = unsafe extern "C" fn(H) -> H;

// Win64 C ABI of the public EOS SDK. Reply and Presence only read the documented prefix.
#[repr(C)]
struct Init {
    version: i32,
    alloc: H,
    realloc: H,
    free: H,
    name: S,
    version_name: S,
    reserved: H,
    sys: H,
    affinity: H,
}
#[repr(C)]
struct Platform {
    version: i32,
    reserved: H,
    product: S,
    sandbox: S,
    client: S,
    secret: S,
    server: i32,
    key: S,
    country: S,
    locale: S,
    deployment: S,
    flags: u64,
    cache: S,
    budget: u32,
    rtc: H,
    options: H,
    system: H,
    timeout: H,
}
#[repr(C)]
struct Credentials {
    version: i32,
    id: S,
    token: S,
    kind: i32,
    system: H,
    external: i32,
}
#[repr(C)]
struct Login {
    version: i32,
    credentials: *const Credentials,
    scopes: i32,
    flags: u64,
}
#[repr(C)]
struct Reply {
    result: i32,
    data: H,
    user: H,
}
#[repr(C)]
struct Pair {
    version: i32,
    local: H,
    target: H,
}
#[repr(C)]
struct Single {
    version: i32,
    local: H,
}
#[repr(C)]
struct Index {
    version: i32,
    local: H,
    index: i32,
}
#[repr(C)]
struct User {
    version: i32,
    user: H,
    country: S,
    display: S,
}
#[repr(C)]
struct LinkedAccountOptions {
    version: i32,
    local: H,
    target: H,
    kind: i32,
}
#[repr(C)]
struct LinkedAccount {
    version: i32,
    kind: i32,
    account_id: S,
}
const EOS_EAT_STEAM: i32 = 1;

#[repr(C)]
struct Presence {
    version: i32,
    status: i32,
    user: H,
    product: S,
    release: S,
    platform: S,
    rich: S,
    count: i32,
    records: H,
    name: S,
}
thread_local! {static REPLY:Cell<Option<(i32,H)>>=const{Cell::new(None)};}
unsafe extern "C" fn reply(p: *const Reply) {
    if let Some(r) = p.as_ref() {
        REPLY.set(Some((r.result, r.user)));
    }
}
unsafe extern "C" fn cached(_: *const Reply) {}
unsafe fn string(s: S) -> String {
    if s.is_null() {
        String::new()
    } else {
        CStr::from_ptr(s).to_string_lossy().to_string()
    }
}
struct Module(H);
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::FreeLibrary(self.0);
        }
    }
}
struct Active {
    handle: H,
    release: unsafe extern "C" fn(H),
    shutdown: unsafe extern "C" fn() -> i32,
}
impl Drop for Active {
    fn drop(&mut self) {
        unsafe {
            if !self.handle.is_null() {
                (self.release)(self.handle);
            }
            (self.shutdown)();
        }
    }
}

pub type Message = Result<Vec<Contact>, &'static str>;
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum SignIn {
    Restore,
    Portal,
}
impl SignIn {
    // EOS_ELoginCredentialType and EOS_ELoginFlags (Win64 SDK).
    fn options(self) -> (i32, u64) {
        match self {
            Self::Restore => (2, 1), // PersistentAuth + EOS_LF_NO_USER_INTERFACE
            Self::Portal => (6, 0),  // AccountPortal, explicitly requested by the user
        }
    }
}

pub fn run(tx: Sender<Message>, requests: Receiver<SignIn>) {
    let result = unsafe { connect(&tx, requests) };
    if let Err(message) = result {
        let _ = tx.send_blocking(Err(message));
    }
}

// reset_epic_contacts drops the SignIn sender on account changes. The UI
// still drains the result channel until this worker releases its EOS handles.
fn wait_for_tick(requests: &Receiver<SignIn>, millis: u64) -> bool {
    !matches!(
        requests.recv_timeout(Duration::from_millis(millis)),
        Err(RecvTimeoutError::Disconnected)
    )
}

pub fn ready() -> bool {
    [
        "DASH_EOS_SDK_DIR",
        "DASH_EOS_PRODUCT_ID",
        "DASH_EOS_SANDBOX_ID",
        "DASH_EOS_DEPLOYMENT_ID",
        "DASH_EOS_CLIENT_ID",
        "DASH_EOS_CLIENT_SECRET",
    ]
    .iter()
    .all(|n| std::env::var_os(n).is_some_and(|s| !s.is_empty()))
}
fn epic_presence(
    status: i32,
    title: &str,
    activity: &str,
    platform: &str,
) -> (Availability, String, String) {
    let availability = match status {
        0 => Availability::Offline,
        1 => Availability::Online,
        2 => Availability::Away,
        3 => Availability::Snooze,
        4 => Availability::Busy,
        _ => Availability::Unknown,
    };
    if !availability.online() {
        return (availability, String::new(), String::new());
    }
    let title = title.trim();
    let game = if title.eq_ignore_ascii_case("Epic Games Launcher") {
        ""
    } else {
        title
    };
    let detail = [activity.trim(), platform.trim()]
        .into_iter()
        .filter(|s| !s.is_empty() && *s != game)
        .collect::<Vec<_>>()
        .join(" · ");
    (availability, game.to_owned(), detail)
}

unsafe fn connect(tx: &Sender<Message>, requests: Receiver<SignIn>) -> Result<(), &'static str> {
    let env = |name| {
        std::env::var(name)
            .ok()
            .and_then(|v| CString::new(v).ok())
            .ok_or("Не настроено приложение Epic Account Services.")
    };
    let dir = std::env::var_os("DASH_EOS_SDK_DIR").ok_or("Не задан путь к EOS SDK.")?;
    let path = std::path::PathBuf::from(dir)
        .join("Bin")
        .join("EOSSDK-Win64-Shipping.dll");
    if !path.is_absolute() || !path.is_file() {
        return Err("Проверьте DASH_EOS_SDK_DIR и папку Bin в EOS SDK.");
    }
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let module = Module(LoadLibraryExW(
        path.as_ptr(),
        null_mut(),
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
    ));
    if module.0.is_null() {
        return Err("Не удалось загрузить EOS SDK для Windows x64.");
    }
    macro_rules! function {
        ($name:literal,$ty:ty) => {{
            let f = GetProcAddress(module.0, concat!("EOS_", $name, "\0").as_ptr())
                .ok_or("Версия EOS SDK не поддерживается.")?;
            std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f)
        }};
    }
    let initialize = function!("Initialize", unsafe extern "C" fn(*const Init) -> i32);
    let shutdown = function!("Shutdown", unsafe extern "C" fn() -> i32);
    let create = function!(
        "Platform_Create",
        unsafe extern "C" fn(*const Platform) -> H
    );
    let release = function!("Platform_Release", unsafe extern "C" fn(H));
    let tick = function!("Platform_Tick", unsafe extern "C" fn(H));
    let login = function!("Auth_Login", Query);
    let friends_query = function!("Friends_QueryFriends", Query);
    let count = function!(
        "Friends_GetFriendsCount",
        unsafe extern "C" fn(H, *const Single) -> i32
    );
    let at = function!(
        "Friends_GetFriendAtIndex",
        unsafe extern "C" fn(H, *const Index) -> H
    );
    let query_user = function!("UserInfo_QueryUserInfo", Query);
    let query_presence = function!("Presence_QueryPresence", Query);
    let copy_user = function!(
        "UserInfo_CopyUserInfo",
        unsafe extern "C" fn(H, *const Pair, *mut *mut User) -> i32
    );
    let copy_presence = function!(
        "Presence_CopyPresence",
        unsafe extern "C" fn(H, *const Pair, *mut *mut Presence) -> i32
    );
    let copy_link = function!(
        "UserInfo_CopyExternalUserInfoByAccountType",
        unsafe extern "C" fn(H, *const LinkedAccountOptions, *mut *mut LinkedAccount) -> i32
    );
    let free_link = function!(
        "UserInfo_ExternalUserInfo_Release",
        unsafe extern "C" fn(*mut LinkedAccount)
    );
    let free_user = function!("UserInfo_Release", unsafe extern "C" fn(*mut User));
    let free_presence = function!("Presence_Info_Release", unsafe extern "C" fn(*mut Presence));
    let init = Init {
        version: 5,
        name: c"DASH".as_ptr(),
        version_name: c"1.0".as_ptr(),
        ..std::mem::zeroed()
    };
    let product = env("DASH_EOS_PRODUCT_ID")?;
    let sandbox = env("DASH_EOS_SANDBOX_ID")?;
    let deployment = env("DASH_EOS_DEPLOYMENT_ID")?;
    let client = env("DASH_EOS_CLIENT_ID")?;
    let secret = env("DASH_EOS_CLIENT_SECRET")?;
    if initialize(&init) != 0 {
        return Err("Ошибка инициализации EOS.");
    }
    let options = Platform {
        version: 15,
        product: product.as_ptr(),
        sandbox: sandbox.as_ptr(),
        deployment: deployment.as_ptr(),
        client: client.as_ptr(),
        secret: secret.as_ptr(),
        flags: 2,
        budget: 3,
        ..std::mem::zeroed()
    };
    let platform = create(&options);
    let _guard = Active {
        handle: platform,
        release,
        shutdown,
    };
    if platform.is_null() {
        return Err("Проверьте идентификаторы продукта Epic.");
    }
    let auth = function!("Platform_GetAuthInterface", Interface)(platform);
    let friends = function!("Platform_GetFriendsInterface", Interface)(platform);
    let users = function!("Platform_GetUserInfoInterface", Interface)(platform);
    let statuses = function!("Platform_GetPresenceInterface", Interface)(platform);
    if [auth, friends, users, statuses].iter().any(|h| h.is_null()) {
        return Err("Для приложения недоступны друзья или статусы Epic.");
    }
    const TIMEOUT: &str = "Истекло время ожидания ответа Epic.";
    let wait = |secs: u64| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(secs) {
            tick(platform);
            if let Some((result, id)) = REPLY.take() {
                return if result == 0 {
                    Ok(id)
                } else {
                    Err("Epic не предоставил доступ. Проверьте согласие и права приложения.")
                };
            }
            if !wait_for_tick(&requests, 32) {
                return Err("Подключение Epic отменено.");
            }
        }
        Err(TIMEOUT)
    };
    // Keep the platform initialized between a silent failure and a manual retry.
    // The SDK cannot be initialized a second time after Shutdown.
    let local = loop {
        let Ok(mode) = requests.recv() else {
            return Ok(());
        };
        let (kind, flags) = mode.options();
        let credentials = Credentials {
            version: 4,
            kind,
            ..std::mem::zeroed()
        };
        let request = Login {
            version: 3,
            credentials: &credentials,
            scopes: 1 | 2 | 4,
            flags,
        };
        login(auth, (&request as *const Login).cast(), null_mut(), reply);
        match wait(if mode == SignIn::Restore { 25 } else { 180 }) {
            Ok(id) if !id.is_null() => break id,
            Ok(_) => return Err("Вход в Epic не завершён."),
            Err(message) if message == TIMEOUT => return Err(message),
            Err(message) => {
                if tx.send_blocking(Err(message)).is_err() {
                    return Ok(());
                }
            }
        }
    };
    let one = Single { version: 1, local };
    friends_query(friends, (&one as *const Single).cast(), null_mut(), reply);
    wait(25)?;
    let mut seen = HashSet::new();
    let mut refresh = Instant::now();
    let mut last = Instant::now() - Duration::from_secs(30);
    let mut previous = None;
    let mut warm = Instant::now();
    loop {
        tick(platform);
        if !wait_for_tick(&requests, 70) || tx.is_closed() {
            break;
        }
        // The first queries populate the SDK cache asynchronously. Read it again
        // promptly during warm-up, without repeating the network queries.
        let interval = if warm.elapsed() < Duration::from_secs(4) {
            Duration::from_millis(300)
        } else {
            Duration::from_secs(10)
        };
        if last.elapsed() < interval {
            continue;
        }
        if refresh.elapsed() > Duration::from_secs(180) {
            friends_query(friends, (&one as *const Single).cast(), null_mut(), cached);
            refresh = Instant::now();
            seen.clear();
            warm = Instant::now();
        }
        let mut contacts = Vec::new();
        for index in 0..count(friends, &one) {
            let target = at(
                friends,
                &Index {
                    version: 1,
                    local,
                    index,
                },
            );
            if target.is_null() {
                continue;
            }
            if seen.insert(target) {
                let q = Pair {
                    version: 1,
                    local,
                    target,
                };
                query_user(users, (&q as *const Pair).cast(), null_mut(), cached);
                query_presence(statuses, (&q as *const Pair).cast(), null_mut(), cached);
            }
            let q = Pair {
                version: 3,
                local,
                target,
            };
            let mut u = null_mut();
            let mut p = null_mut();
            if copy_user(users, &q, &mut u) != 0 || u.is_null() {
                continue;
            }
            let name = string((*u).display);
            free_user(u);
            if name.trim().is_empty() {
                continue;
            }
            let link_options = LinkedAccountOptions {
                version: 1,
                local,
                target,
                kind: EOS_EAT_STEAM,
            };
            let mut link = null_mut();
            let mut linked_steam = None;
            if copy_link(users, &link_options, &mut link) == 0 && !link.is_null() {
                if (*link).kind == EOS_EAT_STEAM {
                    linked_steam =
                        crate::accounts::epic_social::linked_steam_id(&string((*link).account_id));
                }
                free_link(link);
            }
            let mut user = Contact {
                last_played: Default::default(),
                played: Default::default(),
                linked_steam,
                // A stable, opaque handle within this SDK session, never persisted.
                id: target as usize as u64,
                name,
                app: 0,
                game: String::new(),
                availability: Availability::Unknown,
                detail: String::new(),
                photo_url: String::new(),
                store: Store::Epic,
                minutes: 0,
                avatar: String::new(),
            };
            if copy_presence(statuses, &q, &mut p) == 0 && !p.is_null() {
                (user.availability, user.game, user.detail) = epic_presence(
                    (*p).status,
                    &string((*p).name),
                    &string((*p).rich),
                    &string((*p).platform),
                );
                free_presence(p);
            }
            contacts.push(user);
        }
        if previous.as_ref() != Some(&contacts) {
            previous = Some(contacts.clone());
            if tx.send_blocking(Ok(contacts)).is_err() {
                break;
            }
        }
        last = Instant::now();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resetting_account_stops_eos_even_when_ui_still_drains_results() {
        let (sender, requests) = std::sync::mpsc::channel();
        let (results, _ui) = async_channel::unbounded::<super::Message>();
        assert!(super::wait_for_tick(&requests, 0));
        drop(sender);
        assert!(!results.is_closed());
        assert!(!super::wait_for_tick(&requests, 0));
    }

    #[test]
    fn presence_does_not_report_stale_games_or_the_launcher_as_a_game() {
        let (state, title, detail) = epic_presence(4, "Alan Wake II", "Episode 2", "Windows");
        assert_eq!(state, Availability::Busy);
        assert_eq!(title, "Alan Wake II");
        assert_eq!(detail, "Episode 2 · Windows");
        assert_eq!(
            epic_presence(0, "Old", "Yesterday", "Windows"),
            (Availability::Offline, String::new(), String::new())
        );
        assert!(epic_presence(1, "Epic Games Launcher", "", "").1.is_empty());
    }
    #[test]
    fn startup_cannot_show_account_portal() {
        let (kind, flags) = SignIn::Restore.options();
        assert_eq!(kind, 2);
        assert_ne!(flags & 1, 0);
        assert_eq!(SignIn::Portal.options(), (6, 0));
    }
}
