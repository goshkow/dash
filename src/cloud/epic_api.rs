//! Read-only Epic cloud storage. Only the access request carries the login.
//! Signed links belong to one download and must not enter the UI or logs.
use egs_api::EpicGames;
use jiff::Timestamp;
use reqwest::{redirect::Policy, Client, RequestBuilder, StatusCode};
use serde::Deserialize;
use std::{collections::HashMap, sync::Arc, time::Duration};

const ACCESS: &str =
    "https://datastorage-public-service-liveegs.live.use1a.on.epicgames.com/api/v1/access/egstore";
const BUCKET: &str = "https://eos-cloudsaves-live.s3.amazonaws.com/";
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_FILES: usize = 8192;

pub(super) struct Snapshot {
    pub(super) stamp: u64,
    links: Arc<Links>,
    storage: Client,
}

impl Snapshot {
    pub(super) fn has(&self, guid: &str) -> bool {
        self.links.chunks.contains_key(guid)
    }
    pub(super) async fn chunk(&self, guid: &str) -> Result<Vec<u8>, ()> {
        let link = self.links.chunks.get(&chunk_id(guid)?).ok_or(())?;
        read(self.storage.get(link.as_str())).await
    }
}

fn client() -> Result<Client, ()> {
    Client::builder()
        .user_agent(concat!("DASH/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .no_proxy()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| ())
}

fn append(bytes: &mut Vec<u8>, part: &[u8]) -> Result<(), ()> {
    if part.len() > MAX_BYTES - bytes.len() {
        return Err(());
    }
    bytes.extend_from_slice(part);
    Ok(())
}

async fn read(request: RequestBuilder) -> Result<Vec<u8>, ()> {
    let mut reply = request.send().await.map_err(|_| ())?;
    if reply.status() != StatusCode::OK
        || reply.content_length().is_some_and(|n| n > MAX_BYTES as u64)
    {
        return Err(());
    }
    let mut bytes = Vec::new();
    while let Some(part) = reply.chunk().await.map_err(|_| ())? {
        append(&mut bytes, &part)?;
    }
    if bytes.is_empty() {
        return Err(());
    }
    Ok(bytes)
}

fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 160
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn prefix(account: &str, user: &str, app: &str) -> Result<String, ()> {
    if !hex(account, 32) || !account.eq_ignore_ascii_case(user) || !component(app) {
        return Err(());
    }
    Ok(format!("savesync/{account}/{app}/"))
}

fn chunk_id(guid: &str) -> Result<String, ()> {
    hex(guid, 32).then(|| guid.to_ascii_uppercase()).ok_or(())
}

fn chunk_path(path: &str) -> Result<String, ()> {
    let (version, rest) = path.split_once('/').ok_or(())?;
    let (group, file) = rest.split_once('/').ok_or(())?;
    let (hash, guid) = file
        .strip_suffix(".chunk")
        .and_then(|s| s.split_once('_'))
        .ok_or(())?;
    if !matches!(version, "ChunksV2" | "ChunksV3" | "ChunksV4")
        || group.len() != 2
        || !group.bytes().all(|b| b.is_ascii_digit())
        || !hex(hash, 16)
    {
        return Err(());
    }
    chunk_id(guid)
}

// Compare the raw target before URL normalization. No alternate authority,
// encoded separators, relative segments or links for another file are valid.
fn signed(link: &str, path: &str) -> bool {
    let Some((target, query)) = link.split_once('?') else {
        return false;
    };
    link.len() <= 8192
        && target.strip_prefix(BUCKET) == Some(path)
        && query
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'#' && b != b'\\')
        && query.split('&').any(|field| {
            field
                .strip_prefix("X-Amz-Signature=")
                .is_some_and(|v| hex(v, 64))
                || field
                    .strip_prefix("Signature=")
                    .is_some_and(|v| !v.is_empty())
        })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    files: HashMap<String, File>,
    error_code: Option<serde::de::IgnoredAny>,
    error: Option<serde::de::IgnoredAny>,
    errors: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    read_link: String,
    last_modified: Option<String>,
}

struct Manifest {
    modified: Timestamp,
    link: String,
}

pub(super) struct Links {
    root: String,
    manifests: Vec<Manifest>,
    chunks: HashMap<String, String>,
}

impl Links {
    #[cfg(any(test, feature = "previews"))]
    pub(super) fn preview() -> Self {
        Self {
            root: String::new(),
            chunks: HashMap::new(),
            manifests: [1797856620, 1797853000, 1797768400]
                .into_iter()
                .map(|stamp| Manifest {
                    modified: Timestamp::from_second(stamp).unwrap(),
                    link: String::new(),
                })
                .collect(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.manifests.len()
    }

    pub(super) fn stamp(&self, index: usize) -> Option<u64> {
        Some(self.manifests.get(index)?.modified.as_second() as u64)
    }

    pub(super) async fn snapshot(
        self: &Arc<Self>,
        api: &EpicGames,
        user: &str,
        app: &str,
        index: usize,
    ) -> Result<(Snapshot, Vec<u8>), ()> {
        if self.root
            != prefix(
                api.user_details().account_id.as_deref().ok_or(())?,
                user,
                app,
            )?
        {
            return Err(());
        }
        let stamp = self.stamp(index).ok_or(())?;
        let storage = client()?;
        let manifest = read(storage.get(self.manifests[index].link.as_str())).await?;
        Ok((
            Snapshot {
                stamp,
                links: self.clone(),
                storage,
            },
            manifest,
        ))
    }
}

fn select(bytes: &[u8], root: &str) -> Result<Links, ()> {
    let listing: Listing = serde_json::from_slice(bytes).map_err(|_| ())?;
    if listing.error_code.is_some()
        || listing.error.is_some()
        || listing.errors.is_some()
        || listing.files.len() > MAX_FILES
    {
        return Err(());
    }
    let mut chunks = HashMap::new();
    let mut manifests = Vec::new();
    for (key, file) in listing.files {
        let path = key.strip_prefix(root).ok_or(())?;
        if !signed(&file.read_link, &key) {
            return Err(());
        }
        if let Some(name) = path
            .strip_prefix("manifests/")
            .and_then(|s| s.strip_suffix(".manifest"))
        {
            let modified = file
                .last_modified
                .ok_or(())?
                .parse::<Timestamp>()
                .map_err(|_| ())?;
            if !component(name) || modified.as_second() <= 0 {
                return Err(());
            }
            manifests.push(Manifest {
                modified,
                link: file.read_link,
            });
        } else if chunks.insert(chunk_path(path)?, file.read_link).is_some() {
            // A GUID must identify exactly one encoded object.
            return Err(());
        }
    }
    // Chunks without a manifest indicate an incomplete backup, not an empty library.
    if manifests.is_empty() && !chunks.is_empty() {
        return Err(());
    }
    // Keep the full timestamp. Each signed link starts with a distinct validated
    // object key, so exact ties are stable even if Epic renews its signatures.
    manifests.sort_unstable_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.link.cmp(&a.link))
    });
    Ok(Links {
        root: root.into(),
        manifests,
        chunks,
    })
}

pub(super) async fn list(api: &EpicGames, user: &str, app: &str) -> Result<Links, ()> {
    let (root, request) = {
        let session = api.user_details();
        let root = prefix(session.account_id.as_deref().ok_or(())?, user, app)?;
        let token = session.access_token().filter(|s| !s.is_empty()).ok_or(())?;
        let request = client()?.get(format!("{ACCESS}/{root}")).bearer_auth(token);
        (root, request)
    };
    select(&read(request).await?, &root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const OWNER: &str = "0123456789abcdef0123456789abcdef";
    const APP: &str = "Test_1.2";
    const MANIFEST: &str = "manifests/2024.01.01-00.00.00.manifest";
    const GUID: &str = "ABCDEF0123456789abcdef0123456789";
    const CHUNK: &str = "ChunksV4/01/0123456789ABCDEF_ABCDEF0123456789abcdef0123456789.chunk";

    fn key(path: &str) -> String {
        format!("savesync/{OWNER}/{APP}/{path}")
    }

    fn link(path: &str) -> String {
        format!("{BUCKET}{}?X-Amz-Signature={}", key(path), "a".repeat(64))
    }

    fn example() -> Value {
        json!({"files":{
            (key(MANIFEST)): {"lastModified":"2024-01-01T00:00:00.501Z", "readLink":link(MANIFEST)},
            (key(CHUNK)): {"readLink":link(CHUNK)}
        }})
    }

    fn parse(value: Value) -> Result<Links, ()> {
        select(
            &serde_json::to_vec(&value).unwrap(),
            &prefix(OWNER, OWNER, APP).unwrap(),
        )
    }

    #[test]
    fn selects_by_actual_modification_and_preserves_signed_path_case() {
        let mut data = example();
        let older = "manifests/2025.10.11-22.00.00.manifest";
        data["files"][key(older)] = json!({
            "lastModified":"2024-01-01T03:00:00.500+03:00", "readLink":link(older)
        });
        let links = parse(data).unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links.stamp(0), Some(1704067200));
        assert_eq!(links.manifests[0].link, link(MANIFEST));
        assert_eq!(links.manifests[1].link, link(older));
        assert_eq!(links.stamp(2), None);
        for id in [GUID.to_ascii_lowercase(), GUID.to_ascii_uppercase()] {
            assert_eq!(links.chunks[&chunk_id(&id).unwrap()], link(CHUNK));
        }
    }

    #[test]
    fn equal_dates_do_not_merge_backups_and_invalid_old_links_are_rejected() {
        let mut data = example();
        let path = "manifests/second.manifest";
        data["files"][key(path)] = json!({
            "lastModified":"2024-01-01T00:00:00.501Z", "readLink":link(path)
        });
        let links = parse(data.clone()).unwrap();
        assert_eq!(links.len(), 2);
        assert_eq!(links.stamp(0), links.stamp(1));
        assert_eq!(links.manifests[0].link, link(path));
        assert_eq!(links.manifests[1].link, link(MANIFEST));
        data["files"][key(path)] = json!({
            "lastModified":"2020-01-01T00:00:00Z", "readLink":link(path).replace(APP, "Other")
        });
        assert!(parse(data).is_err());
    }

    #[test]
    fn validates_login_and_app_before_issuing_get() {
        assert_eq!(prefix(OWNER, OWNER, APP).unwrap(), key(""));
        assert!(prefix(OWNER, "ffffffffffffffffffffffffffffffff", APP).is_err());
        assert!(prefix("user", "user", APP).is_err());
        for app in [
            "", "..", "a:b:App", "a/b", "a\\b", "a%2fb", "a?extra", "../App", "#App",
        ] {
            assert!(prefix(OWNER, OWNER, app).is_err());
        }
    }

    #[test]
    fn only_a_successful_empty_listing_means_no_saves() {
        assert_eq!(parse(json!({"files":{}})).unwrap().len(), 0);
        for reply in [
            json!({"files":{}, "errorCode":"forbidden"}),
            json!({"files":null}),
            json!({"files":{(key(CHUNK)):{"readLink":link(CHUNK)}}}),
            json!({"files":{(key(MANIFEST)):{"writeLink":link(MANIFEST)}}}),
        ] {
            assert!(parse(reply).is_err());
        }
        for date in [Value::Null, json!("bad"), json!("1969-12-31T23:59:59Z")] {
            let mut data = example();
            data["files"][key(MANIFEST)]["lastModified"] = date;
            assert!(parse(data).is_err());
        }
    }

    #[test]
    fn rejects_foreign_targets_and_paths_even_when_signed() {
        for target in [
            link(MANIFEST).replace("https:", "http:"),
            link(MANIFEST).replace(".com/", ".com.evil.invalid/"),
            link(MANIFEST).replace(".com/", ".com@evil.invalid/"),
            link(MANIFEST).replace(APP, "Other"),
            link(MANIFEST).replace(OWNER, "00000000000000000000000000000000"),
            link(CHUNK),
            format!("{}#fragment", link(MANIFEST)),
            format!("{BUCKET}{}", key(MANIFEST)),
        ] {
            let mut data = example();
            data["files"][key(MANIFEST)]["readLink"] = json!(target);
            assert!(parse(data).is_err());
        }
        for path in [
            key(CHUNK).replace(APP, "Other"),
            key(CHUNK).replace(OWNER, "00000000000000000000000000000000"),
            key("manifests/../bad.manifest"),
            key("manifests/%2e%2e.manifest"),
            key("ChunksV4/00/abc_invalid.chunk"),
            key("ChunksV4/../anything.chunk"),
            key(CHUNK).replace("V4/01", "V4/00"),
        ] {
            let mut data = example();
            data["files"][&path] = json!({
                "readLink":format!("{BUCKET}{path}?Signature=test"), "lastModified":"2025-01-01T00:00:00Z"
            });
            assert!(parse(data).is_err());
        }
    }

    #[test]
    fn limits_unknown_length_downloads_and_invalid_ids() {
        let mut bytes = vec![0; MAX_BYTES - 1];
        append(&mut bytes, &[1]).unwrap();
        assert!(append(&mut bytes, &[2]).is_err());
        assert_eq!(bytes.len(), MAX_BYTES);
        for id in ["", "not-a-guid", "0123456789abcdef0123456789abcde/", CHUNK] {
            assert!(chunk_id(id).is_err());
        }
    }
}
