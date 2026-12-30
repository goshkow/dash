//! Lossless recursive VDF (KeyValues) parser/serializer and managed Steam SSO
//! provisioning for DASH's internal `steam-runtime`.
//! Preserves all unrelated sections and keys; aborts without overwriting when
//! an existing VDF file cannot be parsed cleanly.
use std::{fs, path::Path};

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
    // Steam also records AutoLogin=0 after an unsuccessful sign-in. Only
    // refresh the selected row when provisioning a new DASH session. Leaving
    // contradictory flags makes our own preflight reject it before spawn.
    node.set_str("AutoLogin", "1");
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

const LIBRARY_ERROR: &str = "Не удалось обновить список библиотек встроенного Steam.";

fn read_managed_vdf(path: &Path) -> Result<Option<String>, &'static str> {
    use std::{io::{ErrorKind, Read}, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let parent = path.parent().ok_or(LIBRARY_ERROR)?;
    if !crate::install::is_local_folder(parent) {
        return match fs::symlink_metadata(parent) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            _ => Err(LIBRARY_ERROR),
        };
    }
    let file = match fs::File::options().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(LIBRARY_ERROR),
    };
    if crate::install::file_info(&file).map_err(|_| LIBRARY_ERROR)?.nNumberOfLinks != 1 {
        return Err(LIBRARY_ERROR);
    }
    const LIMIT: usize = 4 * 1024 * 1024;
    let mut raw = String::new();
    file.take(LIMIT as u64 + 1).read_to_string(&mut raw).map_err(|_| LIBRARY_ERROR)?;
    if raw.len() > LIMIT { return Err(LIBRARY_ERROR); }
    Ok(Some(raw))
}

// Insert a single entry before the closing brace. Preserve the existing
// document byte-for-byte, including comments and Valve's app assignments.
fn add_library(raw: &str, library: &str) -> Result<Option<String>, &'static str> {
    let mut parser = Parser {
        bytes: raw.as_bytes(),
        pos: raw.len() - raw.trim_start_matches('\u{feff}').len(),
    };
    let key = parser.next_token().map_err(|_| LIBRARY_ERROR)?.ok_or(LIBRARY_ERROR)?;
    if !key.eq_ignore_ascii_case("libraryfolders")
        || parser.next_token().map_err(|_| LIBRARY_ERROR)?.as_deref() != Some("{")
    {
        return Err(LIBRARY_ERROR);
    }
    let entries = parser.parse_obj(0).map_err(|_| LIBRARY_ERROR)?;
    let close = parser.pos.checked_sub(1).ok_or(LIBRARY_ERROR)?;
    if parser.bytes.get(close) != Some(&b'}') || parser.next_token().map_err(|_| LIBRARY_ERROR)?.is_some() {
        return Err(LIBRARY_ERROR);
    }
    let mut max = 0u32;
    for (key, value) in entries {
        let Ok(index) = key.parse::<u32>() else { continue };
        max = max.max(index);
        let path = match &value {
            VdfValue::Str(path) => Some(path.as_str()),
            VdfValue::Obj(_) => value.get_str("path"),
        };
        if path.is_some_and(|p| super::isolation::same(Path::new(p), Path::new(library))) {
            return Ok(None);
        }
    }
    let slot = max.checked_add(1).ok_or(LIBRARY_ERROR)?.to_string();
    let mut node = VdfValue::Obj(Vec::new());
    node.set_str("path", library);
    node.set_str("label", "DASH");
    node.ensure_obj("apps");
    let mut updated = raw[..close].to_owned();
    if !updated.ends_with('\n') { updated.push('\n'); }
    format_value(&mut updated, &slot, &node, 1);
    updated.push_str(&raw[close..]);
    Ok(Some(updated))
}

pub(super) fn ensure_library_folder(root: &Path, game_dir: &Path) -> Result<(), &'static str> {
    let Some(common) = game_dir.parent().filter(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("common"))) else {
        return Ok(());
    };
    let Some(apps) = common.parent().filter(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("steamapps"))) else {
        return Ok(());
    };
    if !crate::install::is_local_folder(root) || !crate::install::is_local_folder(game_dir) {
        return Err(LIBRARY_ERROR);
    }
    let library = apps.parent().and_then(Path::to_str).ok_or(LIBRARY_ERROR)?.replace('/', "\\");
    let paths = ["config", "steamapps"].map(|dir| root.join(dir).join("libraryfolders.vdf"));
    let old = [read_managed_vdf(&paths[0])?, read_managed_vdf(&paths[1])?];
    // Validate both files before publishing either. If one is missing, seed
    // it from the sibling in this managed client, never from system Steam.
    let prepare = |i: usize| -> Result<Option<String>, &'static str> {
        let raw = old[i].as_deref().or(old[1 - i].as_deref()).unwrap_or("\"libraryfolders\"\n{\n}\n");
        let update = add_library(raw, &library)?;
        Ok(update.or_else(|| old[i].is_none().then(|| raw.to_owned())))
    };
    let updates = [prepare(0)?, prepare(1)?];
    for (i, update) in updates.into_iter().enumerate() {
        if let Some(raw) = update {
            if read_managed_vdf(&paths[i])? != old[i] {
                return Err(LIBRARY_ERROR);
            }
            save_atomic(&paths[i], &raw)?;
        }
    }
    Ok(())
}

const OVERLAY_CONFIG_ERROR: &str = "Не удалось изменить настройку оверлея встроенного Steam.";

// Only add missing keys or change a known flag. A different schema or a
// duplicate on the target path must never replace a user's settings subtree.
fn disable_flag(node: &mut VdfValue, path: &[&str]) -> Result<bool, &'static str> {
    let Some((&key, rest)) = path.split_first() else {
        return match node {
            VdfValue::Str(v) if v == "0" => Ok(false),
            VdfValue::Str(v) if v == "1" => {
                *v = "0".into();
                Ok(true)
            }
            _ => Err(OVERLAY_CONFIG_ERROR),
        };
    };
    let entries = node.as_obj_mut().ok_or(OVERLAY_CONFIG_ERROR)?;
    let mut hits = entries.iter().enumerate()
        .filter_map(|(i, (k, _))| k.eq_ignore_ascii_case(key).then_some(i));
    if let Some(i) = hits.next() {
        if hits.next().is_some() {
            return Err(OVERLAY_CONFIG_ERROR);
        }
        return disable_flag(&mut entries[i].1, rest);
    }
    let mut child = if rest.is_empty() {
        VdfValue::Str("0".into())
    } else {
        VdfValue::Obj(Vec::new())
    };
    disable_flag(&mut child, rest)?;
    entries.push((key.into(), child));
    Ok(true)
}

/// Disable the native overlay without resetting unrelated account or game settings.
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
    let read = || read_managed_vdf(&path).map_err(|_| OVERLAY_CONFIG_ERROR);
    let old = read()?;
    let mut doc = match old.as_deref() {
        None => VdfDoc { key: "UserLocalConfigStore".into(), value: VdfValue::Obj(Vec::new()) },
        Some(raw) => parse_vdf(raw).map_err(|_| OVERLAY_CONFIG_ERROR)?,
    };
    if !doc.key.eq_ignore_ascii_case("UserLocalConfigStore") {
        return Err(OVERLAY_CONFIG_ERROR);
    }
    let app = appid.to_string();
    let mut changed = false;
    for keys in [
        &["system", "EnableGameOverlay"][..],
        &["system", "InGameOverlayEnabled"],
        &["Software", "Valve", "Steam", "EnableGameOverlay"],
        &["Software", "Valve", "Steam", "apps", &app, "OverlayAppEnable"],
    ] {
        changed |= disable_flag(&mut doc.value, keys)?;
    }
    if !changed {
        return Ok(());
    }
    if read()? != old {
        return Err(OVERLAY_CONFIG_ERROR);
    }
    crate::install::write_metadata(&path, serialize_vdf(&doc).as_bytes())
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
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !crate::native::steam_runtime::is_managed_root(root) {
        return false;
    }
    let Ok(guard) = crate::native::steam_runtime::try_setup_lock(root) else { return false };
    if !crate::native::steam_runtime::published_for_live_client(root) {
        return false;
    }
    // Keep the verified image open through ShellExecuteW, including the UAC prompt.
    let Some((exe, _image)) = super::isolation::verified_service(root) else { return false };
    drop(guard);
    let op: Vec<u16> = "runas".encode_utf16().chain([0]).collect();
    let file: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let args: Vec<u16> = "/install".encode_utf16().chain([0]).collect();
    let dir: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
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
    fn overlay_preserves_game_settings_and_repeated_launch_does_not_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("userdata/42/config/localconfig.vdf");
        let disable = || disable_steam_overlay_in_localconfig(dir.path(), 0x0110_0001_0000_002a, 1422450);
        disable().unwrap();
        let original = r#""UserLocalConfigStore" {
            "system" { "EnableGameOverlay" "1" "InGameOverlayEnabled" "0" }
            "Software" { "Valve" { "Steam" {
                "EnableGameOverlay" "1"
                "apps" {
                    "1422450" { "LaunchOptions" "-foo" "Cloud" { "Enabled" "1" } "OverlayAppEnable" "1" }
                    "730" { "OverlayAppEnable" "1" }
                }
            } } }
        }"#;
        fs::write(&path, original).unwrap();
        disable().unwrap();
        let after = fs::read_to_string(&path).unwrap();
        let expected = original.replace(r#""EnableGameOverlay" "1""#, r#""EnableGameOverlay" "0""#)
            .replacen(r#""OverlayAppEnable" "1""#, r#""OverlayAppEnable" "0""#, 1);
        assert_eq!(parse_vdf(&after).unwrap().value, parse_vdf(&expected).unwrap().value);
        let annotated = format!("// preserve formatting\n{after}");
        fs::write(&path, &annotated).unwrap();
        disable().unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), annotated);
    }

    #[test]
    fn overlay_leaves_unexpected_and_ambiguous_localconfig_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("userdata/42/config/localconfig.vdf");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for raw in [
            r#""Other" { "Keep" "1" }"#,
            r#""UserLocalConfigStore" { "Software" "keep" }"#,
            r#""UserLocalConfigStore" { "system" { "EnableGameOverlay" { "Keep" "1" } } }"#,
            r#""UserLocalConfigStore" { "system" {} "System" {} }"#,
        ] {
            fs::write(&path, raw).unwrap();
            assert!(disable_steam_overlay_in_localconfig(dir.path(), 42, 1422450).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
    }

    #[test]
    fn library_registration_inherits_config_only_index_and_preserves_apps() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("managed");
        let game = temp.path().join("Games/steamapps/common/Example");
        let config = root.join("config/libraryfolders.vdf");
        let apps = root.join("steamapps/libraryfolders.vdf");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::create_dir_all(&game).unwrap();
        let old = r#""LibraryFolders" {
    // original library
    "7" { "path" "D:\\Old" "apps" { "123" "456" } }
} // trailing comment"#;
        fs::write(&config, old).unwrap();
        ensure_library_folder(&root, &game).unwrap();
        let first = fs::read_to_string(&config).unwrap();
        assert!(first.contains(r#""apps" { "123" "456" }"#));
        assert!(first.contains("// original library"));
        assert!(first.ends_with("// trailing comment"));
        let mut doc = parse_vdf(&first).unwrap();
        let next = doc.value.get_obj_mut("8").unwrap();
        assert!(next.iter().any(|(k, v)| k == "apps" && matches!(v, VdfValue::Obj(a) if a.is_empty())));
        assert_eq!(fs::read_to_string(&apps).unwrap(), first);
        ensure_library_folder(&root, &game).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), first);
        assert_eq!(fs::read_to_string(&apps).unwrap(), first);
    }

    #[test]
    fn library_registration_rejects_bad_roots_and_preserves_legacy_paths() {
        for raw in [
            r#""libraryfolders" "keep""#,
            r#""other" {}"#,
            r#""libraryfolders" { "4294967295" "D:\\Old" }"#,
            r#""libraryfolders" {} "extra" {}"#,
        ] {
            assert!(add_library(raw, r"D:\Games").is_err());
        }
        let old = r#""LibraryFolders" { "1" "D:\\Games" }"#;
        assert_eq!(add_library(old, "d:/games/"), Ok(None));
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("steamapps/other/common/Game");
        fs::create_dir_all(&game).unwrap();
        ensure_library_folder(temp.path(), &game).unwrap();
        assert!(!temp.path().join("config").exists());
    }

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
    fn fresh_session_repairs_only_the_selected_owners_stale_autologin() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        fs::create_dir(&config).unwrap();
        let path = config.join("loginusers.vdf");
        fs::write(&path, r#""users"
        {
            "76561198000000001" {
                "AccountName" "alpha" "RememberPassword" "1"
                "AutoLogin" "0" "AllowAutoLogin" "1" "MostRecent" "1"
            }
            "76561198000000002" {
                "AccountName" "beta" "RememberPassword" "1"
                "AutoLogin" "0" "MostRecent" "0"
            }
        }"#).unwrap();
        let owner = 76561198000000001;
        let other = 76561198000000002;
        let resume = |id| super::super::remembered::can_resume(dir.path(), id, false);
        assert!(!resume(owner));
        for _ in 0..2 {
            upsert_loginusers(dir.path(), owner, "alpha", None).unwrap();
            assert!(resume(owner));
            assert!(!resume(other));
        }
        let mut users = parse_vdf(&fs::read_to_string(path).unwrap()).unwrap().value;
        let beta = VdfValue::Obj(users.get_obj_mut(&other.to_string()).unwrap().clone());
        assert_eq!(beta.get_str("AutoLogin"), Some("0"));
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
