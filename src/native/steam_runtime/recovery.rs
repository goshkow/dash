//! Recover the Valve-only layout used by older DASH builds. A local list
//! never grants launch rights. Rebuild from the current HTTPS manifest and
//! verified archives before publishing a new private inventory.
use super::*;

pub(super) fn usable_legacy(root: &Path) -> bool {
    legacy_at(root, &crate::library::data_path(), |path| {
        super::super::steam_client::unregistered_runtime(path)
            && super::super::steam_client::verified_launch_binary(&path.join("steam.exe")).is_ok()
    })
}

pub(super) fn legacy_at(root: &Path, base: &Path, independent: impl FnOnce(&Path) -> bool) -> bool {
    if !matches!(
        root.file_name().and_then(|n| n.to_str()),
        Some("steam-runtime" | "steam-runtime-repair")
    ) || root.parent() != Some(base)
        || !crate::install::is_local_folder(root)
        || !crate::install::is_local_folder(&root.join("package"))
        || !ownership::legacy_layout(root)
        || !read_record(root, Inventory::Core)
            .is_some_and(|record| core_images_present(root, &record.entries))
    {
        return false;
    }
    independent(root)
}

pub(super) fn select(base: &Path, legacy: impl Fn(&Path) -> bool) -> PathBuf {
    let primary = base.join("steam-runtime");
    let spare = base.join("steam-runtime-repair");
    // Don't migrate back to an older copy if the original folder was
    // removed by hand after a successful recovery.
    if ownership::owned(&spare) {
        return spare;
    }
    if matches!(fs::symlink_metadata(&primary), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        || ownership::check_destination(&primary).is_ok()
        || legacy(&primary)
    {
        return primary;
    }
    // A genuinely unrelated directory, a junction or a damaged client
    // stays untouched. Setup validates the spare independently under lock.
    spare
}
