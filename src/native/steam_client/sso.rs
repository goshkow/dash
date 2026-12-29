//! Lossless recursive VDF (KeyValues) parser/serializer and managed Steam SSO
//! provisioning for DASH's internal `steam-runtime`.
//! Preserves all unrelated sections and keys; aborts without overwriting when
//! an existing VDF file cannot be parsed cleanly.
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum VdfValue {
    Str(String),
    Obj(Vec<(String, VdfValue)>),
}

impl VdfValue {
    fn as_obj_mut(&mut self) -> Option<&mut Vec<(String, VdfValue)>> {
        match self {
            Self::Obj(entries) => Some(entries),
            Self::Str(_) => None,
        }
    }

    fn ensure_obj(&mut self, key: &str) -> &mut Vec<(String, VdfValue)> {
        let entries = match self {
            Self::Obj(entries) => entries,
            Self::Str(_) => {
                *self = Self::Obj(Vec::new());
                self.as_obj_mut().unwrap()
            }
        };
        if let Some(pos) = entries
            .iter()
            .position(|(k, _)| k.eq_ignore_ascii_case(key))
        {
            if !matches!(entries[pos].1, Self::Obj(_)) {
                entries[pos].1 = Self::Obj(Vec::new());
            }
            entries[pos].1.as_obj_mut().unwrap()
        } else {
            entries.push((key.to_owned(), Self::Obj(Vec::new())));
            entries.last_mut().unwrap().1.as_obj_mut().unwrap()
        }
    }

    #[cfg(test)]
    fn get_obj_mut(&mut self, key: &str) -> Option<&mut Vec<(String, VdfValue)>> {
        self.as_obj_mut()?
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .and_then(|(_, v)| v.as_obj_mut())
    }

    fn set_str(&mut self, key: &str, value: &str) {
        let entries = match self {
            Self::Obj(entries) => entries,
            Self::Str(_) => {
                *self = Self::Obj(Vec::new());
                self.as_obj_mut().unwrap()
            }
        };
        if let Some((_, v)) = entries
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
        {
            *v = Self::Str(value.to_owned());
        } else {
            entries.push((key.to_owned(), Self::Str(value.to_owned())));
        }
    }

    fn get_str(&self, key: &str) -> Option<&str> {
        let Self::Obj(entries) = self else {
            return None;
        };
        entries
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .and_then(|(_, v)| match v {
                Self::Str(s) => Some(s.as_str()),
                Self::Obj(_) => None,
            })
    }
}

pub(super) struct VdfDoc {
    pub(super) key: String,
    pub(super) value: VdfValue,
}

fn escape_vdf(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else if b == b'/' && self.bytes.get(self.pos + 1) == Some(&b'/') {
                self.pos += 2;
                while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn next_token(&mut self) -> Result<Option<String>, ()> {
        self.skip_ws();
        if self.pos >= self.bytes.len() {
            return Ok(None);
        }
        let b = self.bytes[self.pos];
        if b == b'{' || b == b'}' {
            self.pos += 1;
            return Ok(Some((b as char).to_string()));
        }
        if b == b'"' {
            self.pos += 1;
            let mut out = Vec::new();
            while self.pos < self.bytes.len() {
                let c = self.bytes[self.pos];
                self.pos += 1;
                if c == b'"' {
                    return String::from_utf8(out).map(Some).map_err(|_| ());
                }
                if c == b'\\' && self.pos < self.bytes.len() {
                    let esc = self.bytes[self.pos];
                    self.pos += 1;
                    match esc {
                        b'\\' => out.push(b'\\'),
                        b'"' => out.push(b'"'),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        other => {
                            out.push(b'\\');
                            out.push(other);
                        }
                    }
                } else {
                    out.push(c);
                }
            }
            return Err(());
        }
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let c = self.bytes[self.pos];
            if c.is_ascii_whitespace() || c == b'{' || c == b'}' || c == b'"' {
                break;
            }
            self.pos += 1;
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| ())?;
        Ok(Some(slice.to_owned()))
    }

    fn parse_obj(&mut self, depth: usize) -> Result<Vec<(String, VdfValue)>, ()> {
        if depth > 64 {
            return Err(());
        }
        let mut entries = Vec::new();
        loop {
            let Some(key) = self.next_token()? else {
                return Err(());
            };
            if key == "}" {
                return Ok(entries);
            }
            if key == "{" {
                return Err(());
            }
            let Some(val_tok) = self.next_token()? else {
                return Err(());
            };
            let val = if val_tok == "{" {
                VdfValue::Obj(self.parse_obj(depth + 1)?)
            } else if val_tok == "}" {
                return Err(());
            } else {
                VdfValue::Str(val_tok)
            };
            entries.push((key, val));
        }
    }
}

pub(super) fn parse_vdf(raw: &str) -> Result<VdfDoc, ()> {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut parser = Parser {
        bytes: trimmed.as_bytes(),
        pos: 0,
    };
    let key = parser.next_token()?.ok_or(())?;
    if key == "{" || key == "}" {
        return Err(());
    }
    let val_tok = parser.next_token()?.ok_or(())?;
    let value = if val_tok == "{" {
        VdfValue::Obj(parser.parse_obj(0)?)
    } else if val_tok == "}" {
        return Err(());
    } else {
        VdfValue::Str(val_tok)
    };
    if parser.next_token()?.is_some() {
        return Err(());
    }
    Ok(VdfDoc { key, value })
}

fn format_value(out: &mut String, key: &str, value: &VdfValue, indent: usize) {
    for _ in 0..indent {
        out.push('\t');
    }
    out.push('"');
    out.push_str(&escape_vdf(key));
    out.push('"');
    match value {
        VdfValue::Str(s) => {
            out.push_str("\t\t\"");
            out.push_str(&escape_vdf(s));
            out.push_str("\"\n");
        }
        VdfValue::Obj(entries) => {
            out.push('\n');
            for _ in 0..indent {
                out.push('\t');
            }
            out.push_str("{\n");
            for (k, v) in entries {
                format_value(out, k, v, indent + 1);
            }
            for _ in 0..indent {
                out.push('\t');
            }
            out.push_str("}\n");
        }
    }
}

pub(super) fn serialize_vdf(doc: &VdfDoc) -> String {
    let mut out = String::new();
    format_value(&mut out, &doc.key, &doc.value, 0);
    out
}

fn load_or_new(path: &Path, root_key: &str) -> Result<VdfDoc, &'static str> {
    match fs::read_to_string(path) {
        Ok(raw) if !raw.trim().is_empty() => parse_vdf(&raw).map_err(|_| "Не удалось прочитать файл конфигурации Steam."),
        Ok(_) => Ok(VdfDoc {
            key: root_key.to_owned(),
            value: VdfValue::Obj(Vec::new()),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(VdfDoc {
            key: root_key.to_owned(),
            value: VdfValue::Obj(Vec::new()),
        }),
        Err(_) => Err("Не удалось прочитать файл конфигурации Steam."),
    }
}

fn save_atomic(path: &Path, content: &str) -> Result<(), &'static str> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| "Не удалось создать папку конфигурации Steam.")?;
    }
    crate::install::write_metadata(path, content.as_bytes())
        .map_err(|_| "Не удалось сохранить файл конфигурации Steam.")
}

/// Valve's ConnectCache key is lowercase IEEE CRC32 of lowercase account name + "1".
pub(super) fn connect_cache_key(account_name: &str) -> String {
    let lower = account_name.trim().to_ascii_lowercase();
    let crc = crc32fast::hash(lower.as_bytes());
    format!("{crc:x}1")
}

#[cfg(not(any(test, feature = "previews")))]
fn dpapi_encrypt(account_name: &str, token: &str) -> Result<String, &'static str> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
    };
    let lower = account_name.trim().to_ascii_lowercase();
    let mut data_in = CRYPT_INTEGER_BLOB {
        cbData: token.len() as u32,
        pbData: token.as_ptr().cast_mut(),
    };
    let mut entropy = CRYPT_INTEGER_BLOB {
        cbData: lower.len() as u32,
        pbData: lower.as_ptr().cast_mut(),
    };
    let mut data_out = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        CryptProtectData(
            &mut data_in,
            std::ptr::null(),
            &mut entropy,
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )
    };
    if ok == 0 || data_out.pbData.is_null() {
        return Err("Не удалось зашифровать сеанс Steam для локального запуска.");
    }
    let slice = unsafe { std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize) };
    let mut hex = String::with_capacity(slice.len() * 2);
    for b in slice {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    unsafe {
        LocalFree(data_out.pbData.cast());
    }
    Ok(hex)
}

pub(super) fn upsert_loginusers(
    root: &Path,
    steam_id: u64,
    account_name: &str,
    persona_name: Option<&str>,
) -> Result<(), &'static str> {
    let path = root.join("config").join("loginusers.vdf");
    let mut doc = load_or_new(&path, "users")?;
    let id_str = steam_id.to_string();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string();
    // Root object holds SteamID64 keys directly.
    if let VdfValue::Obj(entries) = &mut doc.value {
        for (k, v) in entries.iter_mut() {
            if k != &id_str {
                v.set_str("MostRecent", "0");
            }
        }
    }
    let row = doc.value.ensure_obj(&id_str);
    let mut node = VdfValue::Obj(std::mem::take(row));
    node.set_str("AccountName", account_name);
    if let Some(persona) = persona_name.filter(|s| !s.trim().is_empty()) {
        node.set_str("PersonaName", persona);
    } else if node.get_str("PersonaName").is_none() {
        node.set_str("PersonaName", account_name);
    }
    node.set_str("RememberPassword", "1");
    node.set_str("WantsOfflineMode", "0");
    node.set_str("SkipOfflineModeWarning", "1");
    node.set_str("AllowAutoLogin", "1");
    node.set_str("MostRecent", "1");
    node.set_str("Timestamp", &ts);
    if let VdfValue::Obj(updated) = node {
        *row = updated;
    }
    save_atomic(&path, &serialize_vdf(&doc))
}

#[cfg_attr(feature = "previews", allow(dead_code))]
pub(super) fn upsert_config_account(
    root: &Path,
    steam_id: u64,
    account_name: &str,
) -> Result<(), &'static str> {
    let path = root.join("config").join("config.vdf");
    let mut doc = load_or_new(&path, "InstallConfigStore")?;
    let sw = doc.value.ensure_obj("Software");
    let mut sw_node = VdfValue::Obj(std::mem::take(sw));
    let valve = sw_node.ensure_obj("Valve");
    let mut valve_node = VdfValue::Obj(std::mem::take(valve));
    let steam = valve_node.ensure_obj("Steam");
    let mut steam_node = VdfValue::Obj(std::mem::take(steam));
    let accounts = steam_node.ensure_obj("Accounts");
    let mut accounts_node = VdfValue::Obj(std::mem::take(accounts));
    let acct = accounts_node.ensure_obj(account_name);
    let mut acct_node = VdfValue::Obj(std::mem::take(acct));
    acct_node.set_str("SteamID", &steam_id.to_string());
    if let VdfValue::Obj(v) = acct_node {
        *acct = v;
    }
    if let VdfValue::Obj(v) = accounts_node {
        *accounts = v;
    }
    if let VdfValue::Obj(v) = steam_node {
        *steam = v;
    }
    if let VdfValue::Obj(v) = valve_node {
        *valve = v;
    }
    if let VdfValue::Obj(v) = sw_node {
        *sw = v;
    }
    save_atomic(&path, &serialize_vdf(&doc))
}

pub(super) fn upsert_local_vdf_at(
    local_vdf_path: &Path,
    account_name: &str,
    encrypted_hex: &str,
) -> Result<(), &'static str> {
    let mut doc = load_or_new(local_vdf_path, "MachineUserConfigStore")?;
    let sw = doc.value.ensure_obj("Software");
    let mut sw_node = VdfValue::Obj(std::mem::take(sw));
    let valve = sw_node.ensure_obj("Valve");
    let mut valve_node = VdfValue::Obj(std::mem::take(valve));
    let steam = valve_node.ensure_obj("Steam");
    let mut steam_node = VdfValue::Obj(std::mem::take(steam));
    let cc = steam_node.ensure_obj("ConnectCache");
    let mut cc_node = VdfValue::Obj(std::mem::take(cc));
    cc_node.set_str(&connect_cache_key(account_name), encrypted_hex);
    if let VdfValue::Obj(v) = cc_node {
        *cc = v;
    }
    if let VdfValue::Obj(v) = steam_node {
        *steam = v;
    }
    if let VdfValue::Obj(v) = valve_node {
        *valve = v;
    }
    if let VdfValue::Obj(v) = sw_node {
        *sw = v;
    }
    save_atomic(local_vdf_path, &serialize_vdf(&doc))
}

/// Provisions the selected DASH Steam account into the managed `steam-runtime`
/// without clobbering unrelated accounts or keys.
#[cfg(not(any(test, feature = "previews")))]
pub(super) fn provision_account(
    root: &Path,
    steam_id: u64,
    account_name: &str,
    refresh_token: &str,
) -> Result<(), &'static str> {
    if account_name.trim().is_empty() || refresh_token.trim().is_empty() {
        return Err(super::LOGIN_REQUIRED);
    }
    let encrypted = dpapi_encrypt(account_name, refresh_token)?;
    upsert_loginusers(root, steam_id, account_name, None)?;
    upsert_config_account(root, steam_id, account_name)?;
    let local_vdf = crate::library::local().join("Steam").join("local.vdf");
    upsert_local_vdf_at(&local_vdf, account_name, &encrypted)?;
    super::isolation::apply_managed_registry(root, account_name)?;
    Ok(())
}

/// Register a DASH game library folder in `<root>\config\libraryfolders.vdf`
/// and `<root>\steamapps\libraryfolders.vdf` so managed Steam recognizes
/// games installed outside its root (Cloud saves, Workshop, language).
pub(crate) fn ensure_library_folder(root: &Path, game_dir: &Path) -> Result<(), &'static str> {
    let Some(lib_root) = game_dir
        .ancestors()
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("steamapps"))
        })
        .and_then(Path::parent)
    else {
        return Ok(());
    };
    let lib_str = lib_root.to_string_lossy().replace('/', "\\");
    let lib_norm = lib_str.trim_end_matches('\\').to_ascii_lowercase();
    for rel in [
        PathBuf::from("config").join("libraryfolders.vdf"),
        PathBuf::from("steamapps").join("libraryfolders.vdf"),
    ] {
        let path = root.join(rel);
        let Ok(mut doc) = load_or_new(&path, "libraryfolders") else {
            continue;
        };
        let mut already = false;
        let mut max_idx = 0u32;
        if let VdfValue::Obj(entries) = &doc.value {
            for (k, v) in entries {
                if let Ok(idx) = k.parse::<u32>() {
                    max_idx = max_idx.max(idx);
                }
                if let Some(p) = v.get_str("path") {
                    if p.replace('/', "\\")
                        .trim_end_matches('\\')
                        .to_ascii_lowercase()
                        == lib_norm
                    {
                        already = true;
                    }
                }
            }
        }
        if !already {
            let next_key = (max_idx + 1).to_string();
            let entry = doc.value.ensure_obj(&next_key);
            let mut node = VdfValue::Obj(std::mem::take(entry));
            node.set_str("path", &lib_str);
            node.set_str("label", "DASH");
            node.ensure_obj("apps");
            if let VdfValue::Obj(v) = node {
                *entry = v;
            }
            let _ = save_atomic(&path, &serialize_vdf(&doc));
        }
    }
    Ok(())
}

/// Disable Valve's native in-game overlay for this account and app inside
/// `<root>\userdata\<account32>\config\localconfig.vdf` (100% VAC-safe).
pub(crate) fn disable_steam_overlay_in_localconfig(
    root: &Path,
    owner: u64,
    appid: u32,
) -> Result<(), &'static str> {
    let account32 = (owner as u32).to_string();
    let path = root
        .join("userdata")
        .join(account32)
        .join("config")
        .join("localconfig.vdf");
    let mut doc = load_or_new(&path, "UserLocalConfigStore")?;
    let system = doc.value.ensure_obj("system");
    let mut sys_node = VdfValue::Obj(std::mem::take(system));
    sys_node.set_str("EnableGameOverlay", "0");
    sys_node.set_str("InGameOverlayEnabled", "0");
    if let VdfValue::Obj(v) = sys_node {
        *system = v;
    }
    let sw = doc.value.ensure_obj("Software");
    let mut sw_node = VdfValue::Obj(std::mem::take(sw));
    let valve = sw_node.ensure_obj("Valve");
    let mut valve_node = VdfValue::Obj(std::mem::take(valve));
    let steam = valve_node.ensure_obj("Steam");
    let mut steam_node = VdfValue::Obj(std::mem::take(steam));
    steam_node.set_str("EnableGameOverlay", "0");
    let apps = steam_node.ensure_obj("apps");
    let mut apps_node = VdfValue::Obj(std::mem::take(apps));
    let app = apps_node.ensure_obj(&appid.to_string());
    let mut app_node = VdfValue::Obj(std::mem::take(app));
    app_node.set_str("OverlayAppEnable", "0");
    if let VdfValue::Obj(v) = app_node {
        *app = v;
    }
    if let VdfValue::Obj(v) = apps_node {
        *apps = v;
    }
    if let VdfValue::Obj(v) = steam_node {
        *steam = v;
    }
    if let VdfValue::Obj(v) = valve_node {
        *valve = v;
    }
    if let VdfValue::Obj(v) = sw_node {
        *sw = v;
    }
    save_atomic(&path, &serialize_vdf(&doc))
}

/// Detect whether the Steam Client Service (needed for VAC in CS2/Deadlock) is installed.
pub(crate) fn steam_service_installed() -> bool {
    #[cfg(any(test, feature = "previews"))]
    {
        true
    }
    #[cfg(not(any(test, feature = "previews")))]
    {
        use windows_sys::Win32::System::Registry::*;
        let wide = r"SYSTEM\CurrentControlSet\Services\Steam Client Service"
            .encode_utf16()
            .chain([0])
            .collect::<Vec<u16>>();
        let mut key = std::ptr::null_mut();
        let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide.as_ptr(), 0, KEY_QUERY_VALUE, &mut key) };
        if status == 0 {
            unsafe { RegCloseKey(key) };
            true
        } else {
            false
        }
    }
}

/// Launch `bin\steamservice.exe /install` with UAC elevation.
#[cfg(not(any(test, feature = "previews")))]
pub(crate) fn install_steam_service(root: &Path) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = root.join("bin").join("steamservice.exe");
    if !exe.is_file() {
        return false;
    }
    let op: Vec<u16> = "runas".encode_utf16().chain([0]).collect();
    let file: Vec<u16> = exe.to_string_lossy().encode_utf16().chain([0]).collect();
    let args: Vec<u16> = "/install".encode_utf16().chain([0]).collect();
    let dir: Vec<u16> = root.to_string_lossy().encode_utf16().chain([0]).collect();
    let res = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            args.as_ptr(),
            dir.as_ptr(),
            SW_SHOWNORMAL,
        )
    };
    res as isize > 32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vdf_roundtrip_preserves_unrelated_keys() {
        let raw = r#""MachineUserConfigStore"
{
	"Software"
	{
		"Valve"
		{
			"Steam"
			{
				"OtherKey"		"keep-me"
				"ConnectCache"
				{
					"aaaa11111"		"old-blob"
				}
			}
		}
	}
}"#;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.vdf");
        fs::write(&path, raw).unwrap();
        upsert_local_vdf_at(&path, "UserTwo", "new-blob").unwrap();
        let parsed = parse_vdf(&fs::read_to_string(&path).unwrap()).unwrap();
        let key2 = connect_cache_key("UserTwo");
        let mut root = parsed.value;
        let steam = root
            .get_obj_mut("Software")
            .unwrap()
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case("Valve"))
            .unwrap()
            .1
            .get_obj_mut("Steam")
            .unwrap();
        let steam_node = VdfValue::Obj(steam.clone());
        assert_eq!(steam_node.get_str("OtherKey"), Some("keep-me"));
        let cc = VdfValue::Obj(
            steam_node
                .clone()
                .get_obj_mut("ConnectCache")
                .unwrap()
                .clone(),
        );
        assert_eq!(cc.get_str("aaaa11111"), Some("old-blob"));
        assert_eq!(cc.get_str(&key2), Some("new-blob"));
    }

    #[test]
    fn loginusers_switches_most_recent_without_deleting_other_accounts() {
        let dir = tempfile::tempdir().unwrap();
        upsert_loginusers(dir.path(), 76561198000000001, "alpha", Some("Alpha")).unwrap();
        upsert_loginusers(dir.path(), 76561198000000002, "beta", Some("Beta")).unwrap();
        let doc = parse_vdf(&fs::read_to_string(dir.path().join("config/loginusers.vdf")).unwrap())
            .unwrap();
        let mut v = doc.value;
        let a = VdfValue::Obj(v.get_obj_mut("76561198000000001").unwrap().clone());
        let b = VdfValue::Obj(v.get_obj_mut("76561198000000002").unwrap().clone());
        assert_eq!(a.get_str("MostRecent"), Some("0"));
        assert_eq!(a.get_str("AccountName"), Some("alpha"));
        assert_eq!(b.get_str("MostRecent"), Some("1"));
        assert_eq!(b.get_str("AccountName"), Some("beta"));
    }

    #[test]
    fn malformed_vdf_fails_without_clobbering() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.vdf");
        fs::write(&path, "not valid { vdf").unwrap();
        assert!(upsert_local_vdf_at(&path, "user", "blob").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "not valid { vdf");
    }
}
