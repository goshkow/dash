//! Match a local BuildPatch alias to one licensed artifact. This proves only
//! the installation's identity. Launch still needs a fresh grant and image check.
use super::*;
use crate::library::EpicProbe;

fn local(probe: &EpicProbe) -> Option<Vec<u8>> {
    let path = &probe.manifest;
    if path.parent()? != probe.dir.join(".egstore")
        || !path.extension()?.eq_ignore_ascii_case("manifest")
        || probe.version.trim().is_empty()
    {
        return None;
    }
    let name = relative(path.file_name()?.to_str()?).ok()?;
    storage::check_root(&probe.dir).ok()?;
    let file = checked(&probe.dir, &Path::new(".egstore").join(name)).ok()?;
    let handle = partial_file(&file, false).ok()??;
    let len = handle.metadata().ok()?.len();
    // probe.bytes describes the whole installation, independently of this file.
    if !(1..=MAX_MANIFEST as u64).contains(&len) {
        return None;
    }
    let mut raw = Vec::with_capacity(len as usize);
    handle.take(len + 1).read_to_end(&mut raw).ok()?;
    if raw.len() as u64 != len {
        return None;
    }
    let hint = InstallHint::read(&raw)?;
    (hint.digest == probe.digest && hint.present(&probe.dir, Some(&probe.version))).then_some(raw)
}

pub(crate) fn alias_current(probe: &EpicProbe) -> bool {
    asset_identity(&probe.app).is_ok() && local(probe).is_some()
}

fn temporary(error: &EpicAPIError) -> bool {
    match error {
        EpicAPIError::NetworkError(_) | EpicAPIError::Server | EpicAPIError::FabTimeout => true,
        EpicAPIError::HttpError { status, .. } => {
            status.as_u16() == 408 || status.is_server_error()
        }
        _ => false,
    }
}

fn confirm(
    probe: &EpicProbe,
    grant: impl FnOnce((&str, &str, &str)) -> Option<AssetResponse>,
) -> Option<bool> {
    let Ok(identity) = asset_identity(&probe.app) else {
        return Some(false);
    };
    let Some(raw) = local(probe) else {
        return Some(false);
    };
    match grant(identity)? {
        Ok(meta) => Some(verified(probe, &raw, identity, &meta).is_some()),
        Err(error) => (!temporary(&error)).then_some(false),
    }
}

fn verified(
    probe: &EpicProbe,
    raw: &[u8],
    (ns, item, name): (&str, &str, &str),
    meta: &AssetManifest,
) -> Option<()> {
    if meta.platform.as_deref() != Some("Windows")
        || meta.label.as_deref() != Some("Live")
        || meta.namespace.as_deref() != Some(ns)
        || meta.item_id.as_deref() != Some(item)
        || meta.app.as_deref() != Some(name)
    {
        return None;
    }
    // The route pins the platform and channel. Never disambiguate two
    // advertised builds by picking whichever matches the local file.
    let mut candidates = meta.elements.iter().filter(|e| e.app_name == name);
    let asset = candidates.next()?;
    if candidates.next().is_some() || asset.build_version != probe.version {
        return None;
    }
    let url = asset
        .manifests
        .iter()
        .take(4)
        .find_map(|m| source_url(m.uri.clone()))?;
    let (manifest, _, _) = checked_selected_manifest(
        raw,
        name,
        asset,
        url,
        selection::Mode::Existing(&Packages::default()),
    )
    .ok()??;
    let exe = relative(&manifest.launch_exe_string).ok()?;
    launch_file(&manifest, &exe).map(|_| ())
}

// Only a timed out or temporarily unavailable grant can be retried.
pub(crate) fn confirm_alias(api: &Arc<EpicGames>, probe: &EpicProbe) -> Option<bool> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return Some(false);
        };
        confirm(probe, |identity| {
            let mut api = api.as_ref().clone();
            rt.block_on(async {
                let request = request_assets(&mut api, identity);
                tokio::time::timeout(Duration::from_secs(8), request)
                    .await
                    .ok()
            })
        })
    }))
    .unwrap_or(Some(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egs_api::api::types::{
        asset_manifest::Manifest,
        download_manifest::{FileChunkPart, FileManifestList},
    };

    fn fixture(dir: &Path) -> (EpicProbe, AssetManifest) {
        let exe = b"inert fixture";
        let hash = format!("{:x}", Sha1::digest(exe));
        let id = "00000001000000020000000300000004";
        let raw = DownloadManifest {
            manifest_file_version: 18,
            app_name_string: "InternalPublisherName".into(),
            build_version_string: "v1".into(),
            launch_exe_string: "Game.exe".into(),
            launch_command: "ignored".into(),
            data_group_list: [(id.into(), 7)].into(),
            chunk_hash_list: [(id.into(), 123)].into(),
            chunk_sha_list: Some([(id.into(), hash.clone())].into()),
            chunk_filesize_list: [(id.into(), exe.len() as u128)].into(),
            file_manifest_list: vec![FileManifestList {
                filename: "Game.exe".into(),
                file_hash: hash,
                file_chunk_parts: vec![FileChunkPart {
                    guid: id.into(),
                    offset: 0,
                    size: exe.len() as u128,
                    link: None,
                }],
            }],
            custom_fields: Some(Default::default()),
            ..Default::default()
        }
        .to_vec();
        let probe = EpicProbe {
            app: "ns:item:Retail".into(),
            version: "v1".into(),
            dir: dir.into(),
            manifest: dir.join(".egstore/0123456789ABCDEF0123456789ABCDEF.manifest"),
            digest: <sha2::Sha256 as sha2::Digest>::digest(&raw).into(),
            uid: "fixture".into(),
            bytes: 0,
        };
        fs::create_dir(dir.join(".egstore")).unwrap();
        fs::write(&probe.manifest, &raw).unwrap();
        fs::write(dir.join("Game.exe"), exe).unwrap();
        let grant = AssetManifest {
            platform: Some("Windows".into()),
            label: Some("Live".into()),
            namespace: Some("ns".into()),
            item_id: Some("item".into()),
            app: Some("Retail".into()),
            elements: vec![Element {
                app_name: "Retail".into(),
                build_version: "v1".into(),
                hash: format!("{:x}", Sha1::digest(&raw)),
                manifests: vec![Manifest {
                    uri: "https://cdn.epicgames.com/pkg/game.manifest"
                        .parse()
                        .unwrap(),
                    query_params: vec![],
                }],
                ..Default::default()
            }],
        };
        (probe, grant)
    }

    #[test]
    fn epic_probe_retries_only_temporary_asset_errors() {
        let http = |code| EpicAPIError::HttpError {
            status: reqwest::StatusCode::from_u16(code).unwrap(),
            body: String::new(),
        };
        for code in [408, 500, 503, 599] {
            assert!(temporary(&http(code)), "{code}");
        }
        for code in [400, 401, 403, 404, 429, 499, 600] {
            assert!(!temporary(&http(code)), "{code}");
        }
        assert!(temporary(&EpicAPIError::Server));
        assert!(temporary(&EpicAPIError::FabTimeout));
        let error = reqwest::Client::new().get("http://").build().unwrap_err();
        assert!(temporary(&EpicAPIError::NetworkError(error)));
        assert!(!temporary(&EpicAPIError::InvalidCredentials));
        assert!(!temporary(&EpicAPIError::InvalidParams));
        assert!(!temporary(&EpicAPIError::DeserializationError(
            String::new()
        )));
    }

    #[test]
    fn epic_probe_requires_one_matching_authorized_windows_build() {
        let tmp = tempfile::tempdir().unwrap();
        let (probe, grant) = fixture(tmp.path());
        assert!(alias_current(&probe));
        assert_eq!(confirm(&probe, |_| Some(Ok(grant.clone()))), Some(true));
        assert_eq!(confirm(&probe, |_| None), None);
        assert_eq!(confirm(&probe, |_| Some(Err(EpicAPIError::Server))), None);
        assert_eq!(
            confirm(&probe, |_| Some(Err(EpicAPIError::InvalidCredentials))),
            Some(false)
        );
        let reject = |change: fn(&mut AssetManifest)| {
            let mut other = grant.clone();
            change(&mut other);
            assert_eq!(confirm(&probe, |_| Some(Ok(other))), Some(false));
        };
        reject(|g| g.platform = Some("Mac".into()));
        reject(|g| g.label = Some("Stage".into()));
        reject(|g| g.namespace = Some("other".into()));
        reject(|g| g.item_id = None);
        reject(|g| g.app = Some("Other".into()));
        reject(|g| g.elements[0].app_name = "Other".into());
        reject(|g| g.elements[0].hash = "0".repeat(40));
        reject(|g| g.elements[0].build_version.clear());
        reject(|g| g.elements[0].build_version = "v2".into());
        reject(|g| g.elements[0].manifests.clear());
        reject(|g| g.elements.push(g.elements[0].clone()));
    }

    #[test]
    fn epic_probe_rechecks_exact_local_bytes_and_executable_before_requesting_assets() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut probe, _) = fixture(tmp.path());
        let stale = |p: &EpicProbe| {
            assert!(!alias_current(p));
            assert_eq!(
                confirm(p, |_| panic!("invalid local probe requested assets")),
                Some(false)
            );
        };
        let mut other = probe.clone();
        other.app = "ns:item:../Retail".into();
        stale(&other);
        let mut other = probe.clone();
        other.version = "v2".into();
        stale(&other);
        let mut other = probe.clone();
        other.manifest = tmp.path().join("outside.manifest");
        fs::copy(&probe.manifest, &other.manifest).unwrap();
        stale(&other);
        let mut other = probe.clone();
        other.digest[0] ^= 1;
        stale(&other);
        probe.bytes = fs::metadata(&probe.manifest).unwrap().len() + 13;
        assert!(alias_current(&probe));
        let link = tmp.path().join("other.manifest");
        fs::hard_link(&probe.manifest, &link).unwrap();
        stale(&probe);
        fs::remove_file(link).unwrap();
        fs::remove_file(tmp.path().join("Game.exe")).unwrap();
        stale(&probe);
        fs::write(tmp.path().join("Game.exe"), b"inert fixture").unwrap();
        let mut bytes = fs::read(&probe.manifest).unwrap();
        bytes[0] ^= 1;
        fs::write(&probe.manifest, bytes).unwrap();
        stale(&probe);
    }
}
