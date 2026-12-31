use super::*;
use keyvalues_parser::{Obj, Value};

const INVALID_INFO: &str = "Не удалось прочитать описание игры из Steam";
const INVALID_DEPOT: &str = "Steam прислал некорректные данные о файлах игры";
const INVALID_BUILD: &str = "Steam указал некорректный номер публичной сборки игры";
const INVALID_MANIFEST: &str = "Steam прислал неверный идентификатор манифеста игры";
const NO_WINDOWS: &str = "Для Windows нет подходящих файлов основной игры в Steam";
const NO_PUBLIC: &str = "В Steam нет публичной версии файлов основной игры для Windows";

// Duplicate or ill-typed restrictions must never turn a restricted depot into
// a base-game depot. Steam keys are case insensitive.
fn one<'a>(node: &'a Obj<'_>, name: &str) -> Result<Option<&'a Value<'a>>> {
    let mut values = node
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .flat_map(|(_, v)| v.iter());
    let first = values.next();
    if values.next().is_some() {
        return Err(INVALID_DEPOT);
    }
    Ok(first)
}

fn field<'a>(node: &'a Obj<'_>, name: &str) -> Result<Option<&'a str>> {
    one(node, name)?
        .map(|v| v.get_str().ok_or(INVALID_DEPOT))
        .transpose()
}

fn object<'a>(node: &'a Obj<'_>, name: &str) -> Result<Option<&'a Obj<'a>>> {
    one(node, name)?
        .map(|v| v.get_obj().ok_or(INVALID_DEPOT))
        .transpose()
}

// A malformed OS or beta restriction must not become an unrestricted launch.
// Ignore that row while preserving other supported launch choices.
fn launch_entry(option: &Obj<'_>) -> Result<LaunchEntry> {
    let config = object(option, "config")?;
    let setting = |key| match config {
        Some(config) => field(config, key).map(|s| s.map(str::to_owned)),
        None => Ok(None),
    };
    Ok(LaunchEntry {
        description: None,
        executable: field(option, "executable")?.ok_or(NO_ENTRY)?.to_owned(),
        arguments: field(option, "arguments")?.map(str::to_owned),
        workingdir: field(option, "workingdir")?.map(str::to_owned),
        launch_type: field(option, "type")?.map(str::to_owned),
        oslist: setting("oslist")?,
        osarch: setting("osarch")?,
        betakey: setting("betakey")?,
    })
}

fn launch_config(launch: &Obj<'_>) -> Vec<LaunchEntry> {
    let mut rows = Vec::new();
    for (number, options) in &launch.0 {
        let (Ok(index), [row]) = (number.parse::<u32>(), options.as_slice()) else {
            continue;
        };
        if let Some(entry) = row.get_obj().and_then(|row| launch_entry(row).ok()) {
            rows.push((index, entry));
        }
    }
    rows.sort_by_key(|(index, _)| *index);
    rows.into_iter().map(|(_, row)| row).collect()
}

fn number(s: &str) -> Option<u64> {
    if !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().filter(|n| *n > 0)
}

fn public_manifest(depot: &Obj<'_>) -> Result<Option<u64>> {
    let Some(manifests) = object(depot, "manifests")? else {
        return Ok(None);
    };
    let Some(public) = one(manifests, "public")? else {
        return Ok(None);
    };
    let gid = match public.get_obj() {
        Some(entry) => field(entry, "gid")?,
        None => public.get_str(),
    };
    // An absent public branch is normal for private-only depots. Once the
    // branch is listed, silently skipping it could retire the depot's files.
    gid.and_then(number).map(Some).ok_or(INVALID_MANIFEST)
}

fn excluded(node: &Obj<'_>) -> Result<bool> {
    if let Some(from) = field(node, "depotfromapp")? {
        let from_id = number(from)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(INVALID_DEPOT)?;
        // Only skip Steamworks Common Redistributables (228980) or explicit sharedinstall=1.
        if from_id == crate::library::COMMON_REDISTRIBUTABLES {
            return Ok(true);
        }
        if let Some(flag) = field(node, "sharedinstall")? {
            if flag == "1" || flag.eq_ignore_ascii_case("true") {
                return Ok(true);
            }
        }
    }
    if let Some(realm) = field(node, "realm")? {
        let r = realm.trim();
        if r.eq_ignore_ascii_case("steamchina") || (!r.is_empty() && !r.eq_ignore_ascii_case("steamglobal")) {
            return Ok(true);
        }
    }
    for key in ["optional", "sharedinstall", "lowviolence", "steamdeck"] {
        if let Some(flag) = field(node, key)? {
            if flag == "1" || flag.eq_ignore_ascii_case("true") {
                return Ok(true);
            }
            if flag != "0" && !flag.eq_ignore_ascii_case("false") {
                return Err(INVALID_DEPOT);
            }
        }
    }
    Ok(false)
}

struct Depot<'a> {
    id: u32,
    position: usize,
    dlc: Option<u32>,
    manifest: Option<u64>,
    lang: &'a str,
    arch: &'a str,
}

pub(super) fn plan(data: &[u8], language: &str, appid: u32, owned_dlc: &[u32]) -> Result<Plan> {
    plan_with_owner(
        data,
        language,
        appid,
        InstallHints {
            owned_dlc,
            ..Default::default()
        },
    )
}

pub(super) fn plan_with_owner(
    data: &[u8],
    language: &str,
    appid: u32,
    owner: InstallHints<'_>,
) -> Result<Plan> {
    let InstallHints {
        owned_dlc,
        launch: fallback,
    } = owner;
    let s = std::str::from_utf8(data)
        .map_err(|_| INVALID_INFO)?
        .trim_matches('\0')
        .trim_start_matches('\u{feff}');
    let kv = keyvalues_parser::parse(s)
        .map_err(|_| INVALID_INFO)?
        .into_vdf();
    let app = kv.value.get_obj().ok_or(INVALID_INFO)?;
    if appid == 0 || field(app, "appid")?.is_some_and(|id| number(id) != Some(appid.into())) {
        return Err("Идентификатор игры в описании Steam не совпадает с запрошенным");
    }
    // Choose once before filtering both base and DLC depots by architecture.
    // An explicit launch table, even an empty or restricted one, supersedes
    // the owner's library. Only an absent table can use the fallback.
    let launch = match object(app, "config")? {
        Some(config) => object(config, "launch")?.map(launch_config),
        None => None,
    }
    .or_else(|| (!fallback.is_empty()).then_some(fallback));
    let root = object(app, "depots")?.ok_or("Steam не прислал список файлов игры")?;
    let public = match object(root, "branches")? {
        Some(branches) => object(branches, "public")?,
        None => None,
    };
    let build = match public {
        Some(branch) => field(branch, "buildid")?
            .filter(|id| number(id).is_some())
            .ok_or(INVALID_BUILD)?,
        None => "",
    };
    let mut list = Vec::new();
    let mut fallback_base = Vec::new();
    let mut other_languages = Vec::new();
    let mut empty_reason = NO_WINDOWS;
    for (name, values) in &root.0 {
        let Ok(id) = name.parse::<u32>() else {
            if name
                .trim_start_matches(['+', '-'])
                .bytes()
                .all(|c| c.is_ascii_digit())
                || values.iter().filter_map(Value::get_obj).any(|depot| {
                    depot
                        .keys()
                        .any(|key| key.eq_ignore_ascii_case("manifests"))
                })
            {
                return Err(INVALID_DEPOT);
            }
            continue;
        };
        if id == 0 || name.starts_with(['+', '0']) || values.len() != 1 {
            return Err(INVALID_DEPOT);
        }
        let depot = values[0].get_obj().ok_or(INVALID_DEPOT)?;
        if excluded(depot)? {
            continue;
        }
        let dlc = if let Some(raw) = field(depot, "dlcappid")? {
            let dlc = number(raw)
                .and_then(|n| u32::try_from(n).ok())
                .ok_or(INVALID_DEPOT)?;
            if dlc == appid || !owned_dlc.contains(&dlc) {
                continue;
            }
            Some(dlc)
        } else {
            None
        };
        let mut lang = "";
        let mut arch = "";
        if let Some(config) = object(depot, "config")? {
            if excluded(config)?
                || one(config, "dlcappid")?.is_some()
                || field(config, "oslist")?.is_some_and(|s| !windows(s))
            {
                continue;
            }
            if dlc.is_some()
                && config.keys().any(|key| {
                    ![
                        "language",
                        "oslist",
                        "osarch",
                        "optional",
                        "lowviolence",
                        "sharedinstall",
                        "realm",
                        "steamdeck",
                    ]
                    .iter()
                    .any(|supported| key.eq_ignore_ascii_case(supported))
                })
            {
                continue;
            }
            arch = field(config, "osarch")?.unwrap_or("").trim();
            if let Some(raw) = field(config, "language")?.filter(|s| !s.is_empty()) {
                let Some(&(code, _)) = super::super::language::LANGUAGES
                    .iter()
                    .find(|(code, _)| code.eq_ignore_ascii_case(raw.trim()))
                else {
                    continue;
                };
                lang = code;
            }
        }
        if !matches!(arch, "" | "32" | "64") {
            continue;
        }
        // An existing depot may only be retired as a language swap when
        // the same authenticated reply still lists it for the same DLC.
        let manifest = public_manifest(depot);
        if let Some(app) = dlc {
            if !lang.is_empty() && matches!(manifest, Ok(Some(_))) {
                other_languages.push((app, id, arch, lang));
            }
        }
        let fallback = !(lang.is_empty() || lang == language || lang == "english");
        if fallback && (dlc.is_some() || !matches!(manifest, Ok(Some(_)))) {
            continue;
        }
        let manifest = manifest.map_err(|_| {
            if dlc.is_some() {
                DLC_ACCESS
            } else {
                INVALID_MANIFEST
            }
        })?;
        if manifest.is_some() {
            // keyvalues-parser stores keys in a BTreeMap. Steam mounts files
            // in the publisher's order, which need not match either a numeric
            // or a lexical sort. Decimal keys are borrowed spans of this VDF.
            let std::borrow::Cow::Borrowed(key) = name else {
                return Err(INVALID_DEPOT);
            };
            if !s.as_bytes().as_ptr_range().contains(&key.as_ptr()) {
                return Err(INVALID_DEPOT);
            }
            let entry = Depot {
                id,
                position: key.as_ptr() as usize - s.as_ptr() as usize,
                dlc,
                manifest,
                lang,
                arch,
            };
            if fallback {
                fallback_base.push(entry);
            } else {
                list.push(entry);
            }
        } else if dlc.is_none() {
            empty_reason = NO_PUBLIC;
        }
    }

    // DLC cannot steer the base app's architecture or displace its language.
    let preference = if launch.as_deref().is_some_and(|rows| {
        launches(rows, Some("64")).is_empty() && !launches(rows, Some("32")).is_empty()
    }) {
        ["32", "64"]
    } else {
        ["64", "32"]
    };
    // A foreign language must never redirect an otherwise usable
    // architecture-neutral base game to another executable.
    let candidates = if list.iter().any(|d| d.dlc.is_none()) {
        &list
    } else {
        &fallback_base
    };
    let architecture = preference.into_iter().find(|arch| {
        candidates
            .iter()
            .any(|d| d.dlc.is_none() && d.arch == *arch)
    });
    let selected_arch = architecture.unwrap_or(preference[0]);
    list.retain(|d| d.arch.is_empty() || d.arch == selected_arch);
    // Deterministic fallback: if a game has language-tagged base depots and
    // neither the preferred language nor English exists, keep the first
    // publisher-ordered Windows language, including all its component depots.
    if !list.iter().any(|d| d.dlc.is_none() && !d.lang.is_empty()) {
        fallback_base.retain(|d| d.arch.is_empty() || d.arch == selected_arch);
        if let Some(first) = fallback_base
            .iter()
            .min_by_key(|d| d.position)
            .map(|d| d.lang)
        {
            list.extend(fallback_base.into_iter().filter(|d| d.lang == first));
        }
    }
    let localized = list
        .iter()
        .filter(|d| d.lang == language)
        .map(|d| d.dlc)
        .collect::<std::collections::HashSet<_>>();
    list.retain(|d| d.lang.is_empty() || d.lang == language || !localized.contains(&d.dlc));
    let replaced_languages = other_languages
        .into_iter()
        .filter_map(|(app, id, arch, lang)| {
            ((arch.is_empty() || arch == selected_arch)
                && list.iter().any(|d| {
                    d.dlc == Some(app)
                        && !d.lang.is_empty()
                        && d.lang != lang
                        && d.manifest.is_some()
                }))
            .then_some((app, id))
        })
        .collect();
    let mut depots = vec![];
    let mut dlc = vec![];
    list.sort_unstable_by_key(|d| d.position);
    for d in list.iter().filter(|d| d.dlc.is_none()) {
        depots.push((d.id, d.manifest.ok_or(INVALID_MANIFEST)?));
    }
    if depots.is_empty() {
        return Err(empty_reason);
    }
    for d in list {
        if let Some(id) = d.dlc {
            if build.is_empty() {
                return Err(INVALID_BUILD);
            }
            depots.push((d.id, d.manifest.ok_or(DLC_ACCESS)?));
            dlc.push((id, d.id));
        }
    }
    Ok(Plan {
        build: build.into(),
        depots,
        dlc,
        replaced_languages,
        architecture,
        launch,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(depots: &str) -> String {
        format!(
            r#""appinfo" {{ "appid" "7" "depots" {{
            "branches" {{ "public" {{ "buildid" "500" }} "beta" {{ "buildid" "900" }} }}
            "10" {{ "manifests" {{ "public" "100" }} }}
            {depots}
        }} }}"#
        )
    }

    #[test]
    fn windows_launch_uses_case_insensitive_keys_without_losing_restrictions() {
        let data = game("").replace(
            r#""depots""#,
            r#""Config" { "LAUNCH" {
                "0" { "executable" "beta.exe" "config" { "BetaKey" "beta" } }
                "1" { "executable" "linux.exe" "Config" { "OSList" "linux" } }
                "2" { "executable" "ambiguous.exe" "config" { "oslist" "windows" "OSList" "macos" } }
                "3" { "executable" "malformed.exe" "config" { "osarch" {} } }
                "4" { "Executable" "play.exe" "Arguments" "-play"
                      "WorkingDir" "." "Config" { "OsArch" "64" "OsList" "Windows" } }
            } } "depots""#,
        );
        let selected = plan(data.as_bytes(), "english", 7, &[]).unwrap();
        let rows = selected.launch.unwrap();
        let entries = launches(&rows, Some("64"));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].exe, "play.exe");
        assert_eq!(entries[0].args, "-play");
        assert!(entries[0].working.is_empty());
        assert!(launches(&rows, Some("32")).is_empty());
    }

    #[test]
    fn public_manifest_order_preserves_publisher_priority_after_filtering() {
        // The text also contains numbers unrelated to the position of a
        // depot, including its ID in a preceding comment and nested object.
        let data = game(
            r#"
            // "2" "8"
            "500" { "manifests" { "public" "2" } }
            "1" { "dlcappid" "20" "manifests" { "public" "40" } }
            "8" { "config" {"oslist" "linux"} "manifests" { "public" "80" } }
            "2" { "config" {"language" "russian"} "manifests" { "public" "30" } }
            "33" { "manifests" { "public" "330" } }
        "#,
        );
        let p = plan(data.as_bytes(), "russian", 7, &[20]).unwrap();
        assert_eq!(p.depots, [(10, 100), (500, 2), (2, 30), (33, 330), (1, 40)]);
        assert_eq!(p.dlc, [(20, 1)]);
    }

    #[test]
    fn rust_uses_common_and_win64_files_for_russian_too() {
        // Reduced Rust appinfo. The content depot is common to all platforms,
        // unlike the shared redistributables owned by Steamworks (228980).
        let info = r#""appinfo" {
            "appid" "252490"
            "depots" {
                "branches" { "public" { "buildid" "500" } }
                "228990" { "depotfromapp" "228980" "sharedinstall" "1" }
                "229002" { "depotfromapp" "228980" "sharedinstall" "1" }
                "252492" { "config" { "oslist" "macos" } "manifests" { "public" "200" } }
                "252493" { "config" { "oslist" "linux" "osarch" "64" } }
                "252494" { "manifests" { "public" { "gid" "5415324211360908330" } } }
                "252495" { "config" { "oslist" "windows" "osarch" "64" }
                           "manifests" { "public" { "gid" "7637775952230862388" } } }
                "494560" { "dlcappid" "494560" "config" { "oslist" "macos" "osarch" "32" } }
            }
        }"#;
        for language in ["russian", "english"] {
            let selected = plan(info.as_bytes(), language, 252490, &[494560]).unwrap();
            assert_eq!(selected.architecture, Some("64"));
            assert_eq!(
                selected.depots,
                [(252494, 5415324211360908330), (252495, 7637775952230862388),]
            );
            assert!(selected.dlc.is_empty());
        }
    }

    #[test]
    fn windows_language_tags_preserve_dlc_and_platform_restrictions() {
        let info = game(
            r#"
            "11" { "config" { "language" "English" } "manifests" { "public" "110" } }
            "12" { "config" { "oslist" "linux, Windows" "language" " Russian " }
                   "manifests" { "public" "120" } }
            "13" { "dlcappid" "20" "config" { "language" "RUSSIAN" }
                   "manifests" { "public" "130" } }
            "14" { "config" { "oslist" "macos" "language" "Russian" }
                   "manifests" { "public" "140" } }
            "15" { "config" { "language" " " } "manifests" { "public" "150" } }
        "#,
        );
        let data = format!("\u{feff}{info}\0");
        let base = plan(data.as_bytes(), "russian", 7, &[]).unwrap();
        assert_eq!(base.depots, [(10, 100), (12, 120)]);
        let owned = plan(data.as_bytes(), "russian", 7, &[20]).unwrap();
        assert_eq!(owned.dlc, [(20, 13)]);
        let fallback = plan(data.as_bytes(), "japanese", 7, &[20]).unwrap();
        assert_eq!(fallback.depots, [(10, 100), (11, 110)]);
    }

    #[test]
    fn steam_fallback_keeps_the_first_available_base_language_without_adding_foreign_dlc() {
        let data = game(
            r#"
            "99" { "config" {"language" "german" "oslist" "linux"} "manifests" {"public" "990"} }
            "98" { "config" {"language" "french"} "manifests" {"public" "980"} }
            "11" { "config" {"language" "german"} "manifests" {"public" "110"} }
            "12" { "config" {"language" "french"} "manifests" {"public" "120"} }
            "13" { "dlcappid" "20" "config" {"language" "french"} "manifests" {"public" "130"} }
        "#,
        );
        let p = plan(data.as_bytes(), "russian", 7, &[20]).unwrap();
        assert_eq!(p.depots, [(10, 100), (98, 980), (12, 120)]);
        assert!(p.dlc.is_empty());
        let p = plan(data.as_bytes(), "german", 7, &[20]).unwrap();
        assert_eq!(p.depots, [(10, 100), (11, 110)]);
    }

    #[test]
    fn steam_fallback_never_switches_a_working_base_to_another_architecture() {
        let data = game(
            r#"
            "11" { "config" {"language" "french" "osarch" "32"} "manifests" {"public" "110"} }
            "12" { "config" {"language" "english"} "manifests" {"public" "120"} }
        "#,
        );
        let p = plan(data.as_bytes(), "russian", 7, &[]).unwrap();
        assert_eq!(p.architecture, None);
        assert_eq!(p.depots, [(10, 100), (12, 120)]);
        let only = r#""appinfo" { "depots" {
            "11" { "config" {"language" "french" "osarch" "32"} "manifests" {"public" "110"} }
        } }"#;
        let p = plan(only.as_bytes(), "russian", 7, &[]).unwrap();
        assert_eq!(p.architecture, Some("32"));
        assert_eq!(p.depots, [(11, 110)]);
    }

    #[test]
    fn missing_public_manifest_differs_from_no_windows_depots_or_invalid_info() {
        let data = game("").replace(r#""public" "100""#, r#""beta" "100""#);
        assert!(matches!(
            plan(data.as_bytes(), "russian", 7, &[]),
            Err(NO_PUBLIC)
        ));
        let data = data.replace(r#""10" {"#, r#""10" { "config" { "oslist" "linux" }"#);
        assert!(matches!(
            plan(data.as_bytes(), "russian", 7, &[]),
            Err(NO_WINDOWS)
        ));
        assert!(matches!(
            plan(b"\xff", "russian", 7, &[]),
            Err(INVALID_INFO)
        ));
    }

    #[test]
    fn a_bad_public_gid_cannot_silently_drop_a_second_base_depot() {
        for manifest in [
            r#""public" "0""#,
            r#""public" "bad""#,
            r#""public" "+42""#,
            r#""public" "18446744073709551616""#,
            r#""public" { "gid" "0" }"#,
            r#""public" { "gid" "x" }"#,
            r#""public" { "size" "12" }"#,
            r#""public" { "gid" "42" "GID" "43" }"#,
            r#""public" "42" "Public" "43""#,
        ] {
            let data = game(&format!(r#""11" {{ "manifests" {{ {manifest} }} }}"#));
            assert!(
                matches!(
                    plan(data.as_bytes(), "english", 7, &[]),
                    Err(INVALID_MANIFEST)
                ),
                "{manifest}"
            );
        }
        let private = game(r#""11" { "manifests" { "beta" "200" } }"#);
        assert_eq!(
            plan(private.as_bytes(), "english", 7, &[]).unwrap().depots,
            [(10, 100)]
        );
        let released = private.replace(r#""beta" "200""#, r#""public" "200""#);
        assert_eq!(
            plan(released.as_bytes(), "english", 7, &[]).unwrap().depots,
            [(10, 100), (11, 200)]
        );
    }

    #[test]
    fn invalid_or_duplicate_base_depot_and_build_ids_are_rejected() {
        for depot in ["10", "0", "011", "-1", "4294967296", "11x"] {
            let data = game(&format!(
                r#""{depot}" {{ "manifests" {{ "public" "110" }} }}"#
            ));
            assert!(plan(data.as_bytes(), "english", 7, &[]).is_err(), "{depot}");
        }
        for build in ["0", "", "invalid"] {
            let data = game("").replace("500", build);
            assert!(plan(data.as_bytes(), "english", 7, &[]).is_err());
        }
        for field in [
            "optional",
            "dlcappid",
            "depotfromapp",
            "lowviolence",
            "sharedinstall",
        ] {
            let data = game(&format!(
                r#""11" {{ "{field}" "invalid" "manifests" {{ "public" "110" }} }}"#
            ));
            assert!(plan(data.as_bytes(), "english", 7, &[]).is_err(), "{field}");
        }
    }

    #[test]
    fn steamchina_and_steamdeck_depots_are_excluded_for_desktop_global() {
        let data = game(
            r#"
            "11" { "config" { "realm" "steamchina" } "manifests" { "public" "110" } }
            "12" { "config" { "realm" "steamglobal" } "manifests" { "public" "120" } }
            "13" { "config" { "steamdeck" "1" } "manifests" { "public" "130" } }
            "14" { "dlcappid" "20" "config" { "realm" "steamglobal" } "manifests" { "public" "140" } }
            "15" { "dlcappid" "20" "config" { "realm" "steamchina" } "manifests" { "public" "150" } }
        "#,
        );
        let p = plan(data.as_bytes(), "english", 7, &[20]).unwrap();
        assert_eq!(p.depots, [(10, 100), (12, 120), (14, 140)]);
        assert_eq!(p.dlc, [(20, 14)]);
    }

    #[test]
    fn direct_dlc_requires_the_matching_app_and_ignores_shared_optional_and_unknown_depots() {
        let data = game(
            r#"
            "11" { "dlcappid" "20" "manifests" { "public" { "gid" "110" } "beta" "111" } }
            "12" { "dlcappid" "21" "manifests" { "public" "120" } }
            "13" { "depotfromapp" "228980" "dlcappid" "20" "manifests" { "public" "130" } }
            "14" { "dlcappid" "20" "optional" "1" "manifests" { "public" "140" } }
            "15" { "DLCAppID" "20" "config" { "optional" "true" } "manifests" { "public" "150" } }
            "16" { "dlcappid" "20" "sharedinstall" "1" "manifests" { "public" "160" } }
            "17" { "DLCAppID" "22" "manifests" { "public" "170" } }
            "18" { "dlcappid" "20" "config" { "region" "unknown" } "manifests" { "public" "180" } }
            "19" { "depotfromapp" "8" "sharedinstall" "1" "manifests" { "public" "190" } }
        "#,
        );
        assert!(plan(data.as_bytes(), "english", 8, &[20]).is_err());
        let base = plan(data.as_bytes(), "english", 7, &[]).unwrap();
        assert_eq!(base.depots, [(10, 100)]);
        assert!(base.dlc.is_empty());
        let selected = plan(data.as_bytes(), "english", 7, &[20]).unwrap();
        assert_eq!(selected.build, "500");
        assert_eq!(selected.depots, [(10, 100), (11, 110)]);
        assert_eq!(selected.dlc, [(20, 11)]);
    }

    #[test]
    fn regional_variants_have_independent_fallbacks_and_proven_dlc_replacements() {
        let data = game(
            r#"
        "11" { "config" {"language" "latam"} "manifests" {"public" "110"} }
        "12" { "config" {"language" "spanish"} "manifests" {"public" "120"} }
        "13" { "dlcappid" "20" "config" {"language" "english"} "manifests" {"public" "130"} }
        "14" { "dlcappid" "20" "config" {"language" "spanish"} "manifests" {"public" "140"} }
        "15" { "dlcappid" "20" "config" {"language" "latam" "oslist" "linux"} "manifests" {"public" "150"} }
        "16" { "dlcappid" "20" "manifests" {"public" "160"} }
        "#,
        );
        let es = plan(data.as_bytes(), "spanish", 7, &[20]).unwrap();
        assert_eq!(es.depots, [(10, 100), (12, 120), (14, 140), (16, 160)]);
        assert_eq!(es.replaced_languages, [(20, 13)]);
        let mx = plan(data.as_bytes(), "latam", 7, &[20]).unwrap();
        assert_eq!(mx.depots, [(10, 100), (11, 110), (13, 130), (16, 160)]);
        assert_eq!(mx.replaced_languages, [(20, 14)]);
        let no_access = plan(data.as_bytes(), "spanish", 7, &[]).unwrap();
        assert!(no_access.dlc.is_empty() && no_access.replaced_languages.is_empty());
    }
    #[test]
    fn dlc_uses_base_architecture_and_selects_language_per_app() {
        let data = game(
            r#"
            "11" { "config" { "osarch" "32" "language" "english" } "manifests" { "public" "110" } }
            "12" { "dlcappid" "20" "config" { "osarch" "64" } "manifests" { "public" "120" } }
            "13" { "dlcappid" "20" "config" { "osarch" "32" "language" "russian" } "manifests" { "public" "130" } }
            "14" { "dlcappid" "20" "config" { "language" "english" } "manifests" { "public" "140" } }
            "15" { "dlcappid" "21" "config" { "language" "english" } "manifests" { "public" "150" } }
            "16" { "dlcappid" "21" "config" { "oslist" "linux" } "manifests" { "public" "160" } }
        "#,
        );
        let selected = plan(data.as_bytes(), "russian", 7, &[20, 21]).unwrap();
        assert_eq!(selected.architecture, Some("32"));
        assert_eq!(
            selected.depots,
            [(10, 100), (11, 110), (13, 130), (15, 150)]
        );
        assert_eq!(selected.dlc, [(20, 13), (21, 15)]);
    }

    #[test]
    fn incomplete_public_dlc_cannot_be_reported_as_installed() {
        // Beta-only DLC (no public branch) is safely skipped without aborting
        // the base game; malformed public branches still fail closed.
        let beta_only = game(r#""11" { "dlcappid" "20" "manifests" { "beta" "123" } }"#);
        let beta_plan = plan(beta_only.as_bytes(), "english", 7, &[20]).unwrap();
        assert_eq!(beta_plan.depots, [(10, 100)]);
        assert!(beta_plan.dlc.is_empty());

        for manifest in [r#""public" "0""#, r#""public" { "gid" "bad" }"#] {
            let data = game(&format!(
                r#""11" {{ "dlcappid" "20" "manifests" {{ {manifest} }} }}"#
            ));
            assert!(matches!(
                plan(data.as_bytes(), "english", 7, &[20]),
                Err(DLC_ACCESS)
            ));
            assert_eq!(
                plan(data.as_bytes(), "english", 7, &[]).unwrap().depots,
                [(10, 100)]
            );
        }
        let duplicate =
            game(r#""11" { "dlcappid" "20" "DLCAppID" "21" "manifests" { "public" "999" } }"#);
        assert!(plan(duplicate.as_bytes(), "english", 7, &[20]).is_err());
        let only_dlc = game(r#""11" { "dlcappid" "20" "manifests" { "public" "110" } }"#)
            .replace(r#""10" {"#, r#""10" { "optional" "1""#);
        assert!(plan(only_dlc.as_bytes(), "english", 7, &[20]).is_err());
    }
}
