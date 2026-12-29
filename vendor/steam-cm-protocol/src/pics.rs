use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use futures_util::future::join_all;
use tokio::time::timeout;

use crate::{
    connection::{Connection, ConnectionState},
    emsg::EMsg,
    error::{Error, Result},
    friends::LaunchEntry,
    kv::{self, KVValue},
    message::Packet,
    protobuf::{
        CMsgClientPicsAccessTokenRequest, CMsgClientPicsAccessTokenResponse,
        CMsgClientPicsProductInfoRequest, CMsgClientPicsProductInfoResponse, CMsgProtoBufHeader,
        c_msg_client_pics_product_info_request,
    },
};

const ACCESS_TOKEN_BATCH_SIZE: usize = 250;
const PRODUCT_INFO_BATCH_SIZE: usize = 100;
const MAX_IN_FLIGHT: usize = 3;
const TOKEN_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppCatalogInfo {
    pub appid: u32,
    pub name: String,
    pub img_icon_url: Option<String>,
    /// Steam appinfo `common.type`, lowercased ("game", "application", "tool", "dlc", …).
    /// `None` when the app's product info was never resolved or carried no type.
    pub app_type: Option<String>,
    /// Only the public branch from the returned PICS appinfo.
    pub public_build_id: Option<u64>,
    /// Appinfo `config.installdir` — the game's folder name under `steamapps/common/`.
    pub installdir: Option<String>,
    /// Appinfo `config/launch` entries — used by the direct (no-Steam) launch path.
    pub launch: Vec<LaunchEntry>,
}

/// Library entries we surface: real games plus owned software/tools. DLC, soundtracks (music),
/// videos, demos, configs, etc. are dropped — as are never-resolved empty rows. A named app whose
/// type we couldn't read is kept so a parse miss never silently loses a real game.
fn is_library_entry(app: &AppCatalogInfo) -> bool {
    classified_app(app) || (app.app_type.is_none() && !app.name.is_empty())
}

pub async fn load_owned_app_catalog(
    connection: &Connection,
    state: &ConnectionState,
    package_ids: Vec<u32>,
) -> Result<Vec<AppCatalogInfo>> {
    Ok(
        load_owned_inventory(connection, state, package_ids, &HashSet::new())
            .await?
            .games,
    )
}

/// App ID to the sorted, unique personal package IDs that explicitly include it.
pub type PersonalPackages = HashMap<u32, Vec<u32>>;

/// DLC is separate from launchable games. Both endpoints must be explicit
/// members of the caller's eligible license packages in this PICS pass.
#[derive(Default)]
pub struct OwnedInventory {
    pub games: Vec<AppCatalogInfo>,
    pub dlc: HashMap<u32, Vec<u32>>,
    pub personal: PersonalPackages,
    /// Every requested package and its member apps were actually classified.
    /// A DLC-only inventory can be a confirmed empty games list.
    pub complete: bool,
}

pub async fn load_owned_inventory(
    connection: &Connection,
    state: &ConnectionState,
    package_ids: Vec<u32>,
    eligible_packages: &HashSet<u32>,
) -> Result<OwnedInventory> {
    load_owned_inventory_with_tokens(connection, state, package_ids, eligible_packages, |_| None)
        .await
}

/// Use PICS package access tokens issued in this connection's license list.
/// These only save a lookup. Package membership and app info still come from PICS.
pub async fn load_owned_inventory_with_tokens(
    connection: &Connection,
    state: &ConnectionState,
    package_ids: Vec<u32>,
    eligible_packages: &HashSet<u32>,
    issued: impl Fn(u32) -> Option<u64>,
) -> Result<OwnedInventory> {
    let package_ids = normalized_ids(package_ids);
    if package_ids.is_empty() {
        return Ok(OwnedInventory {
            complete: true,
            ..Default::default()
        });
    }

    tracing::info!(
        packages = package_ids.len(),
        "PICS library package resolution started"
    );

    let (mut package_tokens, missing) = package_access(&package_ids, eligible_packages, issued);
    let from_licenses = package_tokens.keys().copied().collect();
    package_tokens.extend(access_tokens_for_packages(connection, state, &missing).await?);
    let (appids, eligible, complete) = resolve_package_appids(
        connection,
        state,
        &package_ids,
        &package_tokens,
        eligible_packages,
        &from_licenses,
    )
    .await?;
    if appids.is_empty() {
        return Ok(OwnedInventory {
            complete,
            ..Default::default()
        });
    }

    tracing::info!(
        packages = package_ids.len(),
        appids = appids.len(),
        "PICS package resolution completed"
    );

    let app_tokens = access_tokens_for_apps(connection, state, &appids).await?;
    let mut apps = resolve_app_infos(connection, state, &appids, &app_tokens, eligible).await?;
    apps.complete &= complete;

    tracing::info!(
        appids = appids.len(),
        apps = apps.games.len(),
        "PICS app info resolution completed"
    );

    Ok(apps)
}

fn package_access(
    ids: &[u32],
    eligible: &HashSet<u32>,
    issued: impl Fn(u32) -> Option<u64>,
) -> (HashMap<u32, u64>, Vec<u32>) {
    let mut tokens = HashMap::new();
    let mut missing = Vec::new();
    for &id in ids {
        if eligible.contains(&id)
            && let Some(token) = issued(id).filter(|&t| t != 0)
        {
            tokens.insert(id, token);
        } else {
            missing.push(id);
        }
    }
    (tokens, missing)
}

// Keep one small window of requests on the same connection. Drain each
// window before propagating errors so siblings finish unregistering their
// streams. join_all preserves the pairing even if replies arrive out of order.
async fn for_each_batch<T, F: Future<Output = Result<T>>>(
    ids: &[u32],
    size: usize,
    request: impl Fn(&[u32]) -> F,
    mut consume: impl FnMut(&[u32], T),
) -> Result<()> {
    for window in ids.chunks(size * MAX_IN_FLIGHT) {
        let chunks = window.chunks(size);
        let replies = join_all(chunks.clone().map(&request)).await;
        for (chunk, reply) in chunks.zip(replies) {
            consume(chunk, reply?);
        }
    }
    Ok(())
}

async fn access_tokens_for_packages(
    connection: &Connection,
    state: &ConnectionState,
    package_ids: &[u32],
) -> Result<HashMap<u32, u64>> {
    let mut tokens = HashMap::new();

    for_each_batch(
        package_ids,
        ACCESS_TOKEN_BATCH_SIZE,
        |chunk| request_access_tokens(connection, state, vec![], chunk.to_vec()),
        |chunk, response| {
            for token in response.package_access_tokens {
                if let (Some(id), Some(token)) = (token.packageid, token.access_token)
                    && chunk.contains(&id)
                {
                    tokens.insert(id, token);
                }
            }
            if !response.package_denied_tokens.is_empty() {
                tracing::debug!(
                    denied = response.package_denied_tokens.len(),
                    "PICS package access tokens denied"
                );
            }
        },
    )
    .await?;

    Ok(tokens)
}

async fn access_tokens_for_apps(
    connection: &Connection,
    state: &ConnectionState,
    appids: &[u32],
) -> Result<HashMap<u32, u64>> {
    let mut tokens = HashMap::new();

    for_each_batch(
        appids,
        ACCESS_TOKEN_BATCH_SIZE,
        |chunk| request_access_tokens(connection, state, chunk.to_vec(), vec![]),
        |chunk, response| {
            for token in response.app_access_tokens {
                if let (Some(id), Some(token)) = (token.appid, token.access_token)
                    && chunk.contains(&id)
                {
                    tokens.insert(id, token);
                }
            }
            if !response.app_denied_tokens.is_empty() {
                tracing::debug!(
                    denied = response.app_denied_tokens.len(),
                    "PICS app access tokens denied"
                );
            }
        },
    )
    .await?;

    Ok(tokens)
}

async fn request_access_tokens(
    connection: &Connection,
    state: &ConnectionState,
    appids: Vec<u32>,
    packageids: Vec<u32>,
) -> Result<CMsgClientPicsAccessTokenResponse> {
    let packet = timeout(
        TOKEN_TIMEOUT,
        connection.request(
            EMsg::ClientPICSAccessTokenRequest,
            session_header(state),
            &CMsgClientPicsAccessTokenRequest { packageids, appids },
        ),
    )
    .await
    .map_err(|_| Error::Transport("PICS access-token request timed out".to_owned()))??;
    check_reply(&packet, state, EMsg::ClientPICSAccessTokenResponse)?;
    packet.decode_body()
}

fn check_reply(packet: &Packet, state: &ConnectionState, expected: EMsg) -> Result<()> {
    if packet.emsg != expected.raw()
        || packet.jobid_target().is_none()
        || packet
            .header
            .steamid
            .is_some_and(|id| Some(id) != state.steamid)
        || packet
            .header
            .client_sessionid
            .is_some_and(|id| Some(id) != state.client_session_id)
        || packet.header.eresult.is_some_and(|result| result != 1)
    {
        return Err(Error::InvalidResponse("unexpected PICS response"));
    }
    Ok(())
}

enum Product {
    Package,
    App,
}

async fn for_each_product(
    connection: &Connection,
    state: &ConnectionState,
    product: Product,
    ids: &[u32],
    tokens: &HashMap<u32, u64>,
    mut consume: impl FnMut(&[u32], CMsgClientPicsProductInfoResponse),
) -> Result<()> {
    use c_msg_client_pics_product_info_request::{AppInfo, PackageInfo};

    for_each_batch(
        ids,
        PRODUCT_INFO_BATCH_SIZE,
        |chunk| {
            let mut request = CMsgClientPicsProductInfoRequest {
                packages: vec![],
                apps: vec![],
                meta_data_only: Some(false),
                num_prev_failed: Some(0),
                obsolete_supports_package_tokens: Some(1),
                sequence_number: Some(1),
                single_response: Some(false),
            };
            for &id in chunk {
                let access_token = Some(tokens.get(&id).copied().unwrap_or_default());
                match product {
                    Product::Package => request.packages.push(PackageInfo {
                        packageid: Some(id),
                        access_token,
                    }),
                    Product::App => request.apps.push(AppInfo {
                        appid: Some(id),
                        access_token,
                        only_public_obsolete: Some(false),
                    }),
                }
            }
            request_product_info_stream(connection, state, request)
        },
        |chunk, replies| {
            for reply in replies {
                consume(chunk, reply);
            }
        },
    )
    .await
}

#[derive(Default)]
struct PackageMembers {
    all: HashSet<u32>,
    personal: PersonalPackages,
}

impl PackageMembers {
    fn add(&mut self, package: u32, apps: Vec<u32>, eligible: &HashSet<u32>) {
        let personal = eligible.contains(&package);
        for app in apps {
            self.all.insert(app);
            if personal {
                self.personal.entry(app).or_default().push(package);
            }
        }
    }
}

async fn resolve_package_appids(
    connection: &Connection,
    state: &ConnectionState,
    package_ids: &[u32],
    package_tokens: &HashMap<u32, u64>,
    eligible_packages: &HashSet<u32>,
    from_licenses: &HashSet<u32>,
) -> Result<(Vec<u32>, PersonalPackages, bool)> {
    let mut members = PackageMembers::default();
    let mut resolved = HashSet::new();
    let mut empty_parse_logs = 0usize;

    for retry in [false, true] {
        // A token may have rotated since the license push. Retry only
        // unresolved packages that skipped their ordinary token lookup.
        let retry_ids;
        let fresh;
        let (ids, tokens) = if retry {
            retry_ids = unresolved_issued(from_licenses, &resolved);
            if retry_ids.is_empty() {
                break;
            }
            fresh = access_tokens_for_packages(connection, state, &retry_ids).await?;
            (retry_ids.as_slice(), &fresh)
        } else {
            (package_ids, package_tokens)
        };
        for_each_product(
            connection,
            state,
            Product::Package,
            ids,
            tokens,
            |chunk, response| {
                for package in response.packages {
                    let packageid = package.packageid.unwrap_or_default();
                    if !chunk.contains(&packageid) || package.missing_token.unwrap_or(false) {
                        continue;
                    }
                    if let Some(buffer) = package.buffer {
                        match parse_package_members(packageid, &buffer) {
                            Some(package_appids) => {
                                resolved.insert(packageid);
                                members.add(packageid, package_appids, eligible_packages);
                            }
                            None if empty_parse_logs < 3 => {
                                empty_parse_logs += 1;
                                tracing::warn!(
                                    packageid,
                                    buffer_len = buffer.len(),
                                    "PICS package buffer binary KV parse failed"
                                );
                            }
                            _ => {}
                        }
                    }
                }
            },
        )
        .await?;
    }

    Ok((
        normalized_ids(members.all),
        members.personal,
        resolved.len() == package_ids.len(),
    ))
}

fn unresolved_issued(from_licenses: &HashSet<u32>, resolved: &HashSet<u32>) -> Vec<u32> {
    normalized_ids(from_licenses.difference(resolved).copied())
}

fn classified_app(app: &AppCatalogInfo) -> bool {
    matches!(
        app.app_type.as_deref(),
        Some("game" | "application" | "tool")
    )
}

fn retain_personal_apps(personal: &mut PersonalPackages, apps: &HashMap<u32, AppCatalogInfo>) {
    personal.retain(|app, packages| {
        if !apps.get(app).is_some_and(classified_app) {
            return false;
        }
        packages.sort_unstable();
        packages.dedup();
        !packages.is_empty()
    });
}

async fn resolve_app_infos(
    connection: &Connection,
    state: &ConnectionState,
    appids: &[u32],
    app_tokens: &HashMap<u32, u64>,
    mut personal: PersonalPackages,
) -> Result<OwnedInventory> {
    let mut parents = HashMap::new();
    let mut parsed_count = 0usize;
    let mut named_count = 0usize;
    let mut empty_name_logs = 0usize;
    let mut apps_by_id = HashMap::with_capacity(appids.len());

    for_each_product(
        connection,
        state,
        Product::App,
        appids,
        app_tokens,
        |chunk, response| {
            for app in response.apps {
                let Some(appid) = app.appid else { continue };
                if !chunk.contains(&appid) || app.missing_token.unwrap_or(false) {
                    continue;
                }
                let Some(buffer) = app.buffer else { continue };
                match parse_app_with_parent(appid, &buffer) {
                    Some((parsed, parent)) => {
                        if let Some(parent) = parent
                            && personal.contains_key(&appid)
                            && personal.contains_key(&parent)
                        {
                            parents.insert(appid, parent);
                        } else {
                            parents.remove(&appid);
                        }
                        parsed_count += 1;
                        if parsed.name.is_empty() {
                            if empty_name_logs < 3 {
                                empty_name_logs += 1;
                                tracing::debug!(
                                    appid,
                                    buffer_len = buffer.len(),
                                    buffer_prefix = hex_prefix(&buffer, 128),
                                    "PICS app-info parsed without a name"
                                );
                            }
                        } else {
                            named_count += 1;
                        }
                        apps_by_id.insert(appid, parsed);
                    }
                    None if empty_name_logs < 3 => {
                        empty_name_logs += 1;
                        tracing::debug!(
                            appid,
                            buffer_len = buffer.len(),
                            buffer_prefix = hex_prefix(&buffer, 128),
                            "PICS app-info parse failed"
                        );
                    }
                    None => {}
                }
            }
        },
    )
    .await?;

    let mut dlc = HashMap::<u32, Vec<u32>>::new();
    for (child, parent) in parents {
        if apps_by_id.get(&parent).is_some_and(classified_app) {
            dlc.entry(parent).or_default().push(child);
        }
    }
    for children in dlc.values_mut() {
        children.sort_unstable();
    }
    retain_personal_apps(&mut personal, &apps_by_id);
    let complete =
        apps_by_id.len() == appids.len() && apps_by_id.values().all(|app| app.app_type.is_some());
    let mut apps: Vec<AppCatalogInfo> = apps_by_id.into_values().collect();
    let before_filter = apps.len();
    apps.retain(is_library_entry);
    let dropped = before_filter - apps.len();
    apps.sort_by_key(|app| app.appid);
    tracing::info!(
        appids = appids.len(),
        parsed = parsed_count,
        named = named_count,
        "PICS app info parsing completed"
    );
    tracing::info!(
        kept = apps.len(),
        dropped,
        "PICS type filter (dropped dlc/music/video/empty rows)"
    );
    Ok(OwnedInventory {
        games: apps,
        dlc,
        personal,
        complete,
    })
}

async fn request_product_info_stream(
    connection: &Connection,
    state: &ConnectionState,
    request: CMsgClientPicsProductInfoRequest,
) -> Result<Vec<CMsgClientPicsProductInfoResponse>> {
    let (job_id, mut rx) = timeout(
        STREAM_TIMEOUT,
        connection.send_request_stream(
            EMsg::ClientPICSProductInfoRequest,
            session_header(state),
            &request,
        ),
    )
    .await
    .map_err(|_| Error::Transport("PICS product-info request timed out".to_owned()))??;
    let result = async {
        let mut responses = Vec::new();
        loop {
            let packet = timeout(STREAM_TIMEOUT, rx.recv())
                .await
                .map_err(|_| Error::Transport("PICS product-info stream timed out".to_owned()))?
                .ok_or(Error::Closed)??;
            check_reply(&packet, state, EMsg::ClientPICSProductInfoResponse)?;
            let response: CMsgClientPicsProductInfoResponse = packet.decode_body()?;
            let response_pending = response.response_pending.unwrap_or(false);
            tracing::debug!(
                response_bytes = packet.body.len(),
                packages = response.packages.len(),
                apps = response.apps.len(),
                response_pending,
                "PICS product-info stream chunk"
            );
            responses.push(response);
            if !response_pending {
                return Ok(responses);
            }
        }
    }
    .await;
    connection.end_stream(job_id).await;
    result
}

fn session_header(state: &ConnectionState) -> CMsgProtoBufHeader {
    CMsgProtoBufHeader {
        steamid: state.steamid,
        client_sessionid: state.client_session_id,
        ..Default::default()
    }
}

fn normalized_ids<I>(ids: I) -> Vec<u32>
where
    I: IntoIterator<Item = u32>,
{
    let mut ids: Vec<u32> = ids.into_iter().filter(|id| *id != 0).collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Direct members only. A matching active license is checked by the caller.
/// Missing or malformed membership data does not prove an empty package.
pub fn parse_package_members(package: u32, buffer: &[u8]) -> Option<Vec<u32>> {
    let root = kv::parse_binary_kv(buffer)?;
    if let Some(id) = root.get("packageid")
        && id.as_u32() != Some(package)
    {
        return None;
    }
    let entries = root.get("appids")?.as_nested()?;
    let appids = entries
        .iter()
        .map(|(_, value)| value.as_u32().filter(|id| *id != 0))
        .collect::<Option<Vec<_>>>()?;
    Some(normalized_ids(appids))
}

/// Decode one PICS response. The caller must match its app ID to the request.
pub fn parse_app_info(appid: u32, buffer: &[u8]) -> Option<AppCatalogInfo> {
    parse_app_with_parent(appid, buffer).map(|(app, _)| app)
}

/// This relationship only classifies an app. It does not establish ownership.
pub fn parse_app_with_parent(appid: u32, buffer: &[u8]) -> Option<(AppCatalogInfo, Option<u32>)> {
    parse_text_app_info(appid, buffer).or_else(|| parse_binary_app_info(appid, buffer))
}

fn dlc_parent(app: &AppCatalogInfo, parent: Option<u32>, extended: Option<u32>) -> Option<u32> {
    if app.app_type.as_deref() != Some("dlc") || app.appid == 0 {
        return None;
    }
    let id = parent.or(extended)?;
    (id != 0 && id != app.appid && extended.is_none_or(|other| other == id)).then_some(id)
}

fn build_number(value: &str) -> Option<u64> {
    if !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    value.parse().ok().filter(|n| *n > 0)
}

fn hex_prefix(buffer: &[u8], limit: usize) -> String {
    let mut out = String::with_capacity(limit.min(buffer.len()) * 2);
    for byte in buffer.iter().take(limit) {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn parse_binary_app_info(appid: u32, buffer: &[u8]) -> Option<(AppCatalogInfo, Option<u32>)> {
    let root = kv::parse_binary_kv(buffer)?;
    let info = root.get("appinfo").unwrap_or(&root);
    if info
        .get("appid")
        .is_some_and(|id| id.as_u32() != Some(appid))
    {
        return None;
    }
    let common = root
        .get("appinfo")
        .and_then(|appinfo| appinfo.get("common"))
        .or_else(|| root.get("common"))?;
    let name = common
        .get("name")
        .and_then(|value| value.as_str())
        .unwrap_or_default();
    // "icon" is the community JPEG. "clienticon" usually identifies a Windows ICO.
    let icon = ["icon", "clienticon"]
        .into_iter()
        .find_map(|key| {
            common
                .get(key)
                .and_then(|s| s.as_str())
                .filter(|s| !s.is_empty())
        })
        .map(str::to_owned);
    let app_type = common
        .get("type")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase());

    let public_build_id = root
        .get("appinfo")
        .unwrap_or(&root)
        .get("depots")
        .and_then(|n| n.get("branches"))
        .and_then(|n| n.get("public"))
        .and_then(|n| n.get("buildid"))
        .and_then(|n| match n {
            KVValue::Str(value) => build_number(value),
            KVValue::Int(value) if *value > 0 => Some(*value as u64),
            KVValue::Uint64(value) if *value > 0 => Some(*value),
            _ => None,
        });
    let config = root
        .get("appinfo")
        .and_then(|appinfo| appinfo.get("config"))
        .or_else(|| root.get("config"));
    let installdir = config
        .and_then(|config| config.get("installdir"))
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let launch = config
        .and_then(|config| config.get("launch"))
        .map(launch_entries_from_kv)
        .unwrap_or_default();

    let app = AppCatalogInfo {
        appid,
        name: name.to_owned(),
        img_icon_url: icon,
        app_type,
        public_build_id,
        installdir,
        launch,
    };
    let number = |value: &KVValue| value.as_u32().unwrap_or_default();
    let parent = dlc_parent(
        &app,
        common.get("parent").map(number),
        info.get("extended")
            .and_then(|n| n.get("dlcforappid"))
            .map(number),
    );
    Some((app, parent))
}

fn launch_description<'a>(
    localized: impl Fn(&str) -> Option<&'a str>,
    plain: Option<&'a str>,
) -> Option<String> {
    [localized("russian"), localized("english"), plain]
        .into_iter()
        .flatten()
        .filter(|value| !value.chars().any(char::is_control))
        .map(str::trim)
        // Steam's unresolved localization tokens are not display labels.
        .find(|value| !value.is_empty() && !value.starts_with('#'))
        .map(str::to_owned)
}

/// Collect `config/launch` entries from a binary-KV `launch` node (numbered children `0`, `1`, …).
fn launch_entries_from_kv(launch: &KVValue) -> Vec<LaunchEntry> {
    let Some(children) = launch.as_nested() else {
        return Vec::new();
    };
    children
        .iter()
        .filter_map(|(_, entry)| {
            let executable = entry
                .get("executable")
                .and_then(|value| value.as_str())
                .filter(|value| !value.is_empty())?
                .to_owned();
            let cfg = entry.get("config");
            let str_field = |node: Option<&KVValue>, key: &str| {
                node.and_then(|node| node.get(key))
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
            };
            Some(LaunchEntry {
                executable,
                description: launch_description(
                    |lang| entry.get("description_loc")?.get(lang)?.as_str(),
                    entry.get("description").and_then(KVValue::as_str),
                ),
                arguments: str_field(Some(entry), "arguments"),
                workingdir: str_field(Some(entry), "workingdir"),
                launch_type: str_field(Some(entry), "type"),
                oslist: str_field(cfg, "oslist"),
                osarch: str_field(cfg, "osarch"),
                betakey: str_field(cfg, "betakey"),
            })
        })
        .collect()
}

fn parse_text_app_info(appid: u32, buffer: &[u8]) -> Option<(AppCatalogInfo, Option<u32>)> {
    let text = std::str::from_utf8(buffer)
        .ok()?
        .trim_matches(char::from(0));
    let root = parse_vdf(text)?;
    let info = root.get_node("appinfo").unwrap_or(&root);
    if info
        .get_str("appid")
        .is_some_and(|id| id.parse().ok() != Some(appid))
    {
        return None;
    }
    let common = root
        .get_node("appinfo")
        .and_then(|appinfo| appinfo.get_node("common"))
        .or_else(|| root.get_node("common"))?;
    let name = common.get_str("name").unwrap_or_default();
    let icon = ["icon", "clienticon"]
        .into_iter()
        .find_map(|key| common.get_str(key).filter(|s| !s.is_empty()))
        .map(str::to_owned);
    let app_type = common
        .get_str("type")
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase());

    let public_build_id = root
        .get_node("appinfo")
        .unwrap_or(&root)
        .get_node("depots")
        .and_then(|n| n.get_node("branches"))
        .and_then(|n| n.get_node("public"))
        .and_then(|n| n.get_str("buildid"))
        .and_then(build_number);
    let config = root
        .get_node("appinfo")
        .and_then(|appinfo| appinfo.get_node("config"))
        .or_else(|| root.get_node("config"));
    let installdir = config
        .and_then(|config| config.get_str("installdir"))
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let launch = config
        .and_then(|config| config.get_node("launch"))
        .map(launch_entries_from_vdf)
        .unwrap_or_default();

    let app = AppCatalogInfo {
        appid,
        name: name.to_owned(),
        img_icon_url: icon,
        app_type,
        public_build_id,
        installdir,
        launch,
    };
    let number = |value: &str| value.parse::<u32>().unwrap_or_default();
    let parent = dlc_parent(
        &app,
        common.get_str("parent").map(number),
        info.get_node("extended")
            .and_then(|n| n.get_str("dlcforappid"))
            .map(number),
    );
    Some((app, parent))
}

/// Collect `config/launch` entries from a text-VDF `launch` node (numbered child nodes).
fn launch_entries_from_vdf(launch: &VdfNode) -> Vec<LaunchEntry> {
    launch
        .values
        .iter()
        .filter_map(|(_, value)| match value {
            VdfValue::Node(entry) => {
                let executable = entry
                    .get_str("executable")
                    .filter(|value| !value.is_empty())?
                    .to_owned();
                let cfg = entry.get_node("config");
                let str_field = |node: Option<&VdfNode>, key: &str| {
                    node.and_then(|node| node.get_str(key))
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned)
                };
                Some(LaunchEntry {
                    executable,
                    description: launch_description(
                        |lang| entry.get_node("description_loc")?.get_str(lang),
                        entry.get_str("description"),
                    ),
                    arguments: str_field(Some(entry), "arguments"),
                    workingdir: str_field(Some(entry), "workingdir"),
                    launch_type: str_field(Some(entry), "type"),
                    oslist: str_field(cfg, "oslist"),
                    osarch: str_field(cfg, "osarch"),
                    betakey: str_field(cfg, "betakey"),
                })
            }
            VdfValue::Str(_) => None,
        })
        .collect()
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct VdfNode {
    values: Vec<(String, VdfValue)>,
}

impl VdfNode {
    fn get_node(&self, key: &str) -> Option<&VdfNode> {
        self.values.iter().find_map(|(k, value)| {
            if k.eq_ignore_ascii_case(key)
                && let VdfValue::Node(node) = value
            {
                return Some(node);
            }
            None
        })
    }

    fn get_str(&self, key: &str) -> Option<&str> {
        self.values.iter().find_map(|(k, value)| {
            if k.eq_ignore_ascii_case(key)
                && let VdfValue::Str(s) = value
            {
                return Some(s.as_str());
            }
            None
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VdfValue {
    Node(VdfNode),
    Str(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VdfToken {
    Str(String),
    Open,
    Close,
}

struct VdfLexer<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> VdfLexer<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input: input.as_bytes(),
            pos: 0,
        }
    }

    fn next_token(&mut self) -> Option<VdfToken> {
        self.skip_ws_and_comments();
        let byte = *self.input.get(self.pos)?;
        match byte {
            b'{' => {
                self.pos += 1;
                Some(VdfToken::Open)
            }
            b'}' => {
                self.pos += 1;
                Some(VdfToken::Close)
            }
            b'"' => self.read_quoted_string().map(VdfToken::Str),
            _ => self.read_bare_string().map(VdfToken::Str),
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while self
                .input
                .get(self.pos)
                .is_some_and(|byte| byte.is_ascii_whitespace())
            {
                self.pos += 1;
            }

            if self.input.get(self.pos..self.pos + 2) == Some(b"//") {
                self.pos += 2;
                while self.input.get(self.pos).is_some_and(|byte| *byte != b'\n') {
                    self.pos += 1;
                }
                continue;
            }

            break;
        }
    }

    fn read_quoted_string(&mut self) -> Option<String> {
        self.pos += 1;
        let mut out = Vec::new();
        while let Some(byte) = self.input.get(self.pos).copied() {
            self.pos += 1;
            match byte {
                b'"' => return Some(String::from_utf8_lossy(&out).into_owned()),
                b'\\' => {
                    let escaped = self.input.get(self.pos).copied()?;
                    self.pos += 1;
                    out.push(match escaped {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'r' => b'\r',
                        b'\\' => b'\\',
                        b'"' => b'"',
                        other => other,
                    });
                }
                other => out.push(other),
            }
        }
        None
    }

    fn read_bare_string(&mut self) -> Option<String> {
        let start = self.pos;
        while self
            .input
            .get(self.pos)
            .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'{' && *byte != b'}')
        {
            self.pos += 1;
        }
        (self.pos > start).then(|| String::from_utf8_lossy(&self.input[start..self.pos]).into())
    }
}

fn parse_vdf(text: &str) -> Option<VdfNode> {
    let mut lexer = VdfLexer::new(text);
    parse_vdf_node(&mut lexer, false)
}

fn parse_vdf_node(lexer: &mut VdfLexer<'_>, stop_on_close: bool) -> Option<VdfNode> {
    let mut node = VdfNode::default();

    loop {
        let Some(token) = lexer.next_token() else {
            return (!stop_on_close).then_some(node);
        };
        match token {
            VdfToken::Close if stop_on_close => return Some(node),
            VdfToken::Close => return None,
            VdfToken::Open => return None,
            VdfToken::Str(key) => match lexer.next_token()? {
                VdfToken::Open => {
                    let child = parse_vdf_node(lexer, true)?;
                    node.values.push((key, VdfValue::Node(child)));
                }
                VdfToken::Str(value) => node.values.push((key, VdfValue::Str(value))),
                VdfToken::Close => return None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_access_skips_round_trip_only_for_issued_direct_tokens() {
        let ids = [11, 12, 13, 14];
        let direct = HashSet::from([11, 12, 13, 15]);
        let (tokens, missing) = package_access(&ids, &direct, |id| match id {
            11 => Some(101),
            12 => Some(0),
            13 => None,
            _ => panic!("unrequested or ineligible package"),
        });
        assert_eq!(tokens, HashMap::from([(11, 101)]));
        assert_eq!(missing, [12, 13, 14]);
        assert!(package_access(&[11], &direct, |_| Some(101)).1.is_empty());
        assert_eq!(package_access(&ids, &direct, |_| None).1, ids);
    }

    #[test]
    fn fallback_rechecks_only_unresolved_issued_packages() {
        let issued = HashSet::from([11, 12, 14]);
        let resolved = HashSet::from([11, 13]);
        assert_eq!(unresolved_issued(&issued, &resolved), [12, 14]);
        assert!(unresolved_issued(&issued, &issued).is_empty());
    }

    #[tokio::test]
    async fn concurrent_batches_keep_chunk_identity_and_bound_in_flight_requests() {
        use std::cell::Cell;

        let active = Cell::new(0);
        let peak = Cell::new(0);
        let mut received = Vec::new();
        let ids = (1..=13).collect::<Vec<_>>();
        for_each_batch(
            &ids,
            2,
            |chunk| {
                let first = chunk[0];
                let (active, peak) = (&active, &peak);
                async move {
                    active.set(active.get() + 1);
                    peak.set(peak.get().max(active.get()));
                    tokio::task::yield_now().await;
                    if first == 1 {
                        tokio::task::yield_now().await;
                    }
                    active.set(active.get() - 1);
                    Ok(first)
                }
            },
            |chunk, reply| {
                assert_eq!(reply, chunk[0]);
                received.extend_from_slice(chunk);
            },
        )
        .await
        .unwrap();
        assert_eq!(peak.get(), MAX_IN_FLIGHT);
        assert_eq!(received, ids);
    }

    #[tokio::test]
    async fn failed_batch_drains_siblings_and_stops_before_next_window() {
        use std::cell::Cell;

        let finished = Cell::new(0);
        let result = for_each_batch(
            &[1, 2, 3, 4],
            1,
            |chunk| {
                let id = chunk[0];
                let finished = &finished;
                async move {
                    if id == 1 {
                        return Err(Error::Closed);
                    }
                    tokio::task::yield_now().await;
                    finished.set(finished.get() + 1);
                    Ok(id)
                }
            },
            |_, _| panic!("the first chunk failed"),
        )
        .await;
        assert!(matches!(result, Err(Error::Closed)));
        assert_eq!(finished.get(), MAX_IN_FLIGHT - 1);
    }

    #[test]
    fn pics_replies_must_match_the_request_and_session() {
        let state = ConnectionState {
            steamid: Some(42),
            client_session_id: Some(73),
            ..Default::default()
        };
        let expected = EMsg::ClientPICSAccessTokenResponse;
        let mut packet = Packet {
            emsg: expected.raw(),
            header: CMsgProtoBufHeader {
                jobid_target: Some(5),
                ..session_header(&state)
            },
            body: Default::default(),
        };
        assert!(check_reply(&packet, &state, expected).is_ok());
        assert!(check_reply(&packet, &state, EMsg::ClientPICSProductInfoResponse).is_err());
        packet.header.steamid = Some(41);
        assert!(check_reply(&packet, &state, expected).is_err());
        packet.header.steamid = None;
        packet.header.client_sessionid = Some(72);
        assert!(check_reply(&packet, &state, expected).is_err());
        packet.header.client_sessionid = None;
        assert!(check_reply(&packet, &state, expected).is_ok());
        packet.header.eresult = Some(2);
        assert!(check_reply(&packet, &state, expected).is_err());
        packet.header.eresult = Some(1);
        packet.header.jobid_target = None;
        assert!(check_reply(&packet, &state, expected).is_err());
    }

    fn catalog_app(appid: u32, name: &str, app_type: Option<&str>) -> AppCatalogInfo {
        AppCatalogInfo {
            appid,
            name: name.to_owned(),
            img_icon_url: None,
            app_type: app_type.map(str::to_owned),
            public_build_id: None,
            installdir: None,
            launch: Vec::new(),
        }
    }

    #[test]
    fn personal_packages_only_cover_explicit_classified_members() {
        let direct = HashSet::from([11, 12]);
        let mut members = PackageMembers::default();
        members.add(13, vec![1, 2], &direct);
        members.add(12, vec![1, 3, 4, 5], &direct);
        members.add(11, vec![1], &direct);
        members.add(11, vec![1], &direct);
        assert_eq!(members.all, HashSet::from([1, 2, 3, 4, 5]));
        let apps = HashMap::from([
            (1, catalog_app(1, "Game", Some("game"))),
            (2, catalog_app(2, "Loan", Some("game"))),
            (3, catalog_app(3, "Extra", Some("dlc"))),
            (4, catalog_app(4, "Unknown", None)),
        ]);
        retain_personal_apps(&mut members.personal, &apps);
        assert_eq!(members.personal, HashMap::from([(1, vec![11, 12])]));
    }

    #[test]
    fn type_filter_keeps_games_software_tools_and_named_untyped() {
        // Kept: games, software/applications, tools.
        assert!(is_library_entry(&catalog_app(
            1,
            "Elden Ring",
            Some("game")
        )));
        assert!(is_library_entry(&catalog_app(
            2,
            "Wallpaper Engine",
            Some("application")
        )));
        assert!(is_library_entry(&catalog_app(3, "SteamVR", Some("tool"))));
        // Kept: a named app whose type we couldn't resolve (parse miss must not lose a real game).
        assert!(is_library_entry(&catalog_app(4, "Mystery Game", None)));

        // Dropped: DLC/soundtracks/videos/demos/configs.
        assert!(!is_library_entry(&catalog_app(
            5,
            "Shadow of the Erdtree",
            Some("dlc")
        )));
        assert!(!is_library_entry(&catalog_app(
            6,
            "Original Soundtrack",
            Some("music")
        )));
        assert!(!is_library_entry(&catalog_app(
            7,
            "Launch Trailer",
            Some("video")
        )));
        assert!(!is_library_entry(&catalog_app(8, "Playtest", Some("demo"))));
        // Dropped: never-resolved empty row (no type, no name).
        assert!(!is_library_entry(&catalog_app(9, "", None)));
    }

    #[test]
    fn parses_app_type_from_text_common_section() {
        let data = br#"
            "appinfo"
            {
                "common"
                {
                    "name" "Some DLC"
                    "type" "DLC"
                }
            }
        "#;
        let app = parse_app_info(123, data).expect("app info should parse");
        assert_eq!(app.app_type.as_deref(), Some("dlc"));
        assert!(!is_library_entry(&app));
    }

    #[test]
    fn parses_package_appids_from_binary_kv() {
        let data = [
            0x00, 0x00, // root
            0x00, b'a', b'p', b'p', b'i', b'd', b's', 0x00, 0x02, b'0', 0x00, 10, 0, 0, 0, 0x01,
            b'1', 0x00, b'2', b'0', 0x00, 0x08, 0x08,
        ];

        assert_eq!(parse_package_members(1, &data).unwrap(), vec![10, 20]);
    }

    #[test]
    fn parses_text_app_common_section() {
        let data = br#"
            "appinfo"
            {
                "common"
                {
                    "name" "Half-Life"
                    "clienticon" "abc123"
                }
            }
        "#;

        let app = parse_app_info(70, data).expect("app info should parse");
        assert_eq!(app.appid, 70);
        assert_eq!(app.name, "Half-Life");
        assert_eq!(app.img_icon_url.as_deref(), Some("abc123"));
    }

    #[test]
    fn parses_utf8_text_app_names() {
        let data = b"\"appinfo\"\n{\n\"common\"\n{\n\"name\" \"ACE COMBAT\xe2\x84\xa27: SKIES UNKNOWN\"\n}\n}\n";

        let app = parse_app_info(502500, data).expect("app info should parse");
        assert_eq!(app.name, "ACE COMBAT\u{2122}7: SKIES UNKNOWN");
    }

    #[test]
    fn parses_installdir_and_launch_from_text_config() {
        let data = br#"
            "appinfo"
            {
                "common" { "name" "Portal" "type" "game" }
                "config"
                {
                    "installdir" "Portal"
                    "launch"
                    {
                        "0"
                        {
                            "executable" "hl2.exe"
                            "arguments" "-game portal"
                            "type" "default"
                            "config" { "oslist" "windows" "osarch" "64" }
                        }
                        "1"
                        {
                            "executable" "hl2_linux"
                            "config" { "oslist" "linux" }
                        }
                    }
                }
            }
        "#;

        let app = parse_app_info(400, data).expect("app info should parse");
        assert_eq!(app.installdir.as_deref(), Some("Portal"));
        assert_eq!(app.launch.len(), 2);
        assert_eq!(app.launch[0].executable, "hl2.exe");
        assert_eq!(app.launch[0].arguments.as_deref(), Some("-game portal"));
        assert_eq!(app.launch[0].launch_type.as_deref(), Some("default"));
        assert_eq!(app.launch[0].oslist.as_deref(), Some("windows"));
        assert_eq!(app.launch[0].osarch.as_deref(), Some("64"));
        assert_eq!(app.launch[1].executable, "hl2_linux");
        assert_eq!(app.launch[1].description, None);
        assert_eq!(app.launch[1].oslist.as_deref(), Some("linux"));
        // No common.type changes; still a launchable game.
        assert!(is_library_entry(&app));
    }

    #[test]
    fn launch_labels_skip_invalid_translations_without_dropping_options() {
        let data = r##"
            common { name Example }
            config { launch {
                0 { executable a.exe description Plain
                    description_loc { english Play russian "  Играть  " } }
                1 { executable a.exe description Plain
                    description_loc { russian " #Token" english Play } }
                2 { executable a.exe description " Safe mode "
                    description_loc { russian "Bad\nlabel" english "  " } }
                3 { executable a.exe description "#Token"
                    description_loc { russian {} english "Bad\t" } }
            } }
        "##;
        let app = parse_app_info(1, data.as_bytes()).unwrap();
        let labels: Vec<_> = app
            .launch
            .iter()
            .map(|row| row.description.as_deref())
            .collect();
        assert_eq!(
            labels,
            [Some("Играть"), Some("Play"), Some("Safe mode"), None]
        );
    }

    #[test]
    fn launch_entries_from_kv_reads_numbered_children() {
        // Mirrors the binary-KV path: a `launch` node with numbered child entries.
        let entry0 = KVValue::Nested(vec![
            (
                "executable".to_owned(),
                KVValue::Str("bin/game.exe".to_owned()),
            ),
            ("workingdir".to_owned(), KVValue::Str("bin".to_owned())),
            ("description".to_owned(), KVValue::Str("Plain".to_owned())),
            (
                "description_loc".to_owned(),
                KVValue::Nested(vec![
                    ("english".to_owned(), KVValue::Str("Play".to_owned())),
                    ("russian".to_owned(), KVValue::Str("Играть".to_owned())),
                ]),
            ),
            (
                "config".to_owned(),
                KVValue::Nested(vec![
                    ("oslist".to_owned(), KVValue::Str("windows".to_owned())),
                    ("osarch".to_owned(), KVValue::Str("64".to_owned())),
                ]),
            ),
        ]);
        // An entry with no executable must be skipped.
        let entry1 = KVValue::Nested(vec![(
            "description".to_owned(),
            KVValue::Str("placeholder".to_owned()),
        )]);
        let launch = KVValue::Nested(vec![("0".to_owned(), entry0), ("1".to_owned(), entry1)]);

        let entries = launch_entries_from_kv(&launch);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].executable, "bin/game.exe");
        assert_eq!(entries[0].description.as_deref(), Some("Играть"));
        assert_eq!(entries[0].workingdir.as_deref(), Some("bin"));
        assert_eq!(entries[0].oslist.as_deref(), Some("windows"));
        assert_eq!(entries[0].osarch.as_deref(), Some("64"));
        assert_eq!(entries[0].arguments, None);
    }
}
