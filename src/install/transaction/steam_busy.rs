//! Steam can run another title while DASH publishes this one. Only the
//! target's manifests and work directories matter in the touched libraries.
use crate::install::{checked, partial_file, storage};
use keyvalues_parser::Obj;
use std::{
    fs,
    io::{ErrorKind, Read},
    path::Path,
};

pub(super) fn busy(
    app: u32,
    source: &Path,
    destination: Option<&Path>,
    writer: impl Fn() -> Option<u32>,
) -> bool {
    let mut copies = std::iter::once(source)
        .chain(destination.filter(|d| *d != source))
        .filter_map(|dir| {
            let apps = dir.ancestors().find(|p| {
                p.file_name().is_some_and(|s| s.eq_ignore_ascii_case("steamapps"))
            })?;
            Some((apps, dir))
        })
        .peekable();
    if copies.peek().is_none() {
        return false;
    }
    let Some(pid) = writer() else { return true };
    // Closed clients leave old ACF flags and partial files behind. DASH
    // already supports resuming that work with chunk verification.
    if pid == 0 {
        return false;
    }
    matches!(app, 0 | u32::MAX)
        || copies.any(|(apps, dir)| idle_copy(apps, dir, app) != Some(()))
        || writer() != Some(pid)
}

fn idle_copy(apps: &Path, dir: &Path, app: u32) -> Option<()> {
    storage::check_root(apps).ok()?;
    for sub in ["downloading", "temp"] {
        let rel = Path::new(sub).join(app.to_string());
        let path = checked(apps, &rel).ok()?;
        match fs::read_dir(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Ok(mut entries) => {
                if entries.next().is_some() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let name = format!("appmanifest_{app}.acf");
    let path = checked(apps, Path::new(&name)).ok()?;
    let Some(file) = partial_file(&path, false).ok()? else {
        // A new installation or a clean move destination has no ACF yet.
        return Some(());
    };
    let common = dir.parent()?;
    if !common.file_name()?.eq_ignore_ascii_case("common") || common.parent()? != apps {
        return None;
    }
    const LIMIT: u64 = 4 << 20;
    let mut text = String::new();
    if file.take(LIMIT + 1).read_to_string(&mut text).ok()? as u64 > LIMIT {
        return None;
    }
    idle_manifest(&text, app, dir.file_name()?.to_str()?)
}

fn field<'a>(fields: &'a Obj<'_>, key: &str) -> Option<&'a str> {
    let mut values = fields.iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(key))
        .flat_map(|(_, rows)| rows);
    let first = values.next()?.get_str()?;
    values.next().is_none().then_some(first)
}

fn idle_manifest(text: &str, app: u32, folder: &str) -> Option<()> {
    // Bound the depth of the recursive VDF parser on client-owned data.
    let mut depth = 0u8;
    for byte in text.bytes() {
        match byte {
            b'{' if depth >= 16 => return None,
            b'{' => depth += 1,
            b'}' => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    let kv = keyvalues_parser::parse(text.trim_start_matches('\u{feff}')).ok()?;
    if !kv.key.eq_ignore_ascii_case("AppState") || !kv.bases.is_empty() {
        return None;
    }
    let obj = kv.value.get_obj()?;
    let has = |key: &str| obj.keys().any(|k| k.eq_ignore_ascii_case(key));
    if field(obj, "appid")? != app.to_string()
        || !field(obj, "installdir")?.eq_ignore_ascii_case(folder)
        || !matches!(field(obj, "StateFlags")?, "4" | "6")
        || field(obj, "buildid")?.parse::<u64>().ok()? == 0
        || has("StagedDepots")
        || (has("UpdateResult") && field(obj, "UpdateResult")? != "0")
    {
        return None;
    }
    // An available update may have a nonzero plan but no transferred bytes.
    // Steam also keeps the completed counters from the preceding build.
    for (done, total) in [
        ("BytesDownloaded", "BytesToDownload"),
        ("BytesStaged", "BytesToStage"),
    ] {
        let count = |key: &str| {
            if has(key) { field(obj, key)?.parse::<u64>().ok() } else { Some(0) }
        };
        let (done, total) = (count(done)?, count(total)?);
        if done != 0 && done != total {
            return None;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const POE: u32 = 2694490;
    const ACF: &str = r#""AppState" {
        "appid" "2694490" "installdir" "Path of Exile 2"
        "StateFlags" "6" "buildid" "500" "TargetBuildID" "501"
        "BytesToDownload" "100" "BytesDownloaded" "0"
    }"#;

    #[test]
    #[ignore = "read-only check of idle local Steam library and live process ownership"]
    fn local_steam_pending_patch_is_not_a_writer() {
        let path = std::env::var_os("DASH_POE_FIXTURE").expect("DASH_POE_FIXTURE");
        let dir = Path::new(&path);
        let writer = || crate::native::steam_client::game_writer(POE);
        let pid = writer().expect("expected a single stable Steam (or no client)");
        assert!(dir.join("PathOfExileSteam.exe").is_file());
        assert!(!busy(POE, dir, Some(dir), || Some(123)));
        assert!(!busy(POE, dir, None, writer));
        println!("Idle PoE library, live Steam client: {}", pid != 0);
    }

    #[test]
    fn pending_patch_is_not_a_writer_but_incomplete_or_uncertain_work_is() {
        let safe = |text: &str| idle_manifest(text, POE, "Path of Exile 2").is_some();
        assert!(safe(ACF));
        assert!(safe(&ACF.replace("\"6\"", "\"4\"")));
        assert!(safe(&ACF.replace("\"0\"", "\"100\"")));
        for flags in ["8196", "131078", "1030", "518", "262150", "65542"] {
            assert!(!safe(&ACF.replace("\"6\"", &format!("\"{flags}\""))));
        }
        for text in [
            ACF.replace("2694490", "1422450"),
            ACF.replace("Exile", "Example"),
            ACF.replace("\"0\"", "\"1\""),
            ACF.replace('}', r#""StagedDepots" {} }"#),
            ACF.replace('}', r#""StateFlags" "4" }"#),
            ACF.replace('}', r#""BytesStaged" "1" "BytesToStage" "100" }"#),
            ACF.replace('}', r#""UpdateResult" "2" }"#),
            String::from("invalid"),
        ] {
            assert!(!safe(&text));
        }
    }

    #[test]
    fn other_game_does_not_block_install_move_or_removal_in_idle_library() {
        let tmp = tempfile::tempdir().unwrap();
        let apps = tmp.path().join("steamapps");
        let game = apps.join("common/Path of Exile 2");
        let target = tmp.path().join("other/steamapps/common/Path of Exile 2");
        fs::create_dir_all(&game).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(apps.join("downloading/1422450")).unwrap();
        fs::write(apps.join("downloading/1422450/chunk"), b"x").unwrap();
        let client = || Some(34);
        assert!(!busy(POE, &game, Some(&game), client));
        fs::write(apps.join("appmanifest_2694490.acf"), ACF).unwrap();
        assert!(!busy(POE, &game, None, client));
        assert!(!busy(POE, &game, Some(&target), client));
        assert!(busy(POE, &game, None, || None));
        let pid = std::cell::Cell::new(34);
        assert!(busy(POE, &game, None, || Some(pid.replace(35))));
        let work = tmp.path().join("other/steamapps/temp/2694490");
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("chunk"), b"x").unwrap();
        assert!(busy(POE, &game, Some(&target), client));
        assert!(busy(POE, &target, None, client));
        assert!(!busy(POE, &target, None, || Some(0)));
        assert!(!busy(POE, &game, None, client));
    }
}
