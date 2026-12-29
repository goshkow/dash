//! Read and send a single Epic DM on request. No read receipts, persistent
//! history, automatic retries or alternate client sessions.
//! Wire format: Zyhloh/Unofficial-EGL-Documentation, EpicGames/ChatService
//! and Launcher/Social/Signing.md. Never accept signing keys from a message.
use super::profiles::epic_id;
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use egs_api::EpicGames;
use reqwest::{Client, RequestBuilder, StatusCode};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

mod policy;
mod send;
pub(crate) use send::{Sender, BUSY, MAX_CHARS};
pub(crate) const FILTERED: &str =
    "Epic проверит текст последних сообщений перед показом. DASH не сохранит их на диске";

const CHAT: &str = "https://api.epicgames.dev/epic/chat/v1/public/_";
const KEYS: &str =
    "https://publickey-service-prod.ecbc.live.use1a.on.epicgames.com/publickey/v2/publickey/signing";
const ACCESS: &str = "Epic Games не предоставила этой сессии доступ к переписке";
pub(crate) const RATE_LIMIT: &str = "Слишком много запросов к Epic Games. Повторите позже";
pub(crate) const NETWORK: &str = "Не удалось загрузить переписку Epic Games. Повторите позже";
const INVALID: &str = "Не удалось проверить переписку Epic Games";
const VERIFY: &str = "Не удалось подтвердить подписи сообщений Epic Games";
const NEW_MESSAGE: &str = "social.chat.v1.NEW_MESSAGE";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Row {
    pub id: String,
    pub sent: bool,
    pub timestamp: u64,
    pub text: String,
}

fn opaque(s: &str) -> bool {
    (1..=128).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// Retry classification for GET history only. Access, consent, format and
/// signing failures must never leave the old conversation visible.
pub(crate) fn transient(error: &str) -> bool {
    error == NETWORK || error == super::epic_social::NETWORK
}

pub(crate) fn retryable(error: &str) -> bool {
    transient(error) || rate_limited(error)
}

pub(crate) fn access_denied(error: &str) -> bool {
    matches!(error, ACCESS | policy::DISABLED | FILTERED)
}

pub(crate) fn rate_limited(error: &str) -> bool {
    error == RATE_LIMIT || error == super::epic_social::RATE_LIMIT
}

// Changing the selected DM does not reset a server-imposed read pause.
// Retain only a deadline, never a token, account, URL or message.
static READ_AFTER: AtomicU64 = AtomicU64::new(0);

fn retry_at(value: &str, now: u64) -> Option<u64> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return now.checked_add(seconds);
    }
    chrono::DateTime::parse_from_rfc2822(value)
        .ok()?
        .timestamp()
        .try_into()
        .ok()
}

pub(super) fn note_read_limit(response: &reqwest::Response) {
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        let now = crate::library::now();
        let until = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| retry_at(v.to_str().ok()?, now))
            .unwrap_or(now + 60);
        READ_AFTER.fetch_max(until, Ordering::Relaxed);
    }
}

fn allow_read() -> Result<()> {
    if READ_AFTER.load(Ordering::Relaxed) > crate::library::now() {
        return Err(RATE_LIMIT);
    }
    Ok(())
}

fn status(code: StatusCode) -> Result<()> {
    match code {
        StatusCode::OK => Ok(()),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ACCESS),
        StatusCode::TOO_MANY_REQUESTS => Err(RATE_LIMIT),
        StatusCode::NOT_FOUND => Err("Эта переписка больше недоступна"),
        StatusCode::REQUEST_TIMEOUT
        | StatusCode::BAD_GATEWAY
        | StatusCode::SERVICE_UNAVAILABLE
        | StatusCode::GATEWAY_TIMEOUT
        | StatusCode::INTERNAL_SERVER_ERROR => Err(NETWORK),
        _ => Err(INVALID),
    }
}

fn request_id() -> Result<String> {
    let id = windows::core::GUID::new().map_err(|_| NETWORK)?;
    Ok(format!("{id:?}").to_ascii_lowercase())
}

fn request(request: RequestBuilder, token: &str) -> Result<RequestBuilder> {
    Ok(request
        .bearer_auth(token)
        .header("X-EPIC-CORRELATION-ID", request_id()?))
}

async fn payload(mut response: reqwest::Response) -> Result<Value> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if body.len() + chunk.len() > 1024 * 1024 {
            return Err(INVALID);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| INVALID)
}

async fn get(req: RequestBuilder, token: &str) -> Result<Value> {
    let response = request(req, token)?.send().await.map_err(|e| {
        if e.is_timeout() || e.is_connect() {
            NETWORK
        } else {
            INVALID
        }
    })?;
    note_read_limit(&response);
    status(response.status())?;
    payload(response).await
}

fn hidden(item: &Value) -> bool {
    [
        "deleted",
        "isDeleted",
        "blocked",
        "isBlocked",
        "isHidden",
        "isRemoved",
        "isRedacted",
    ]
    .iter()
    .any(|key| item.get(key).is_some_and(|v| v.as_bool() != Some(false)))
        || item.get("deletedAt").is_some_and(|v| !v.is_null())
}

fn direct<'a>(list: &'a [Value], owner: &str, peer: &str) -> Result<Option<(&'a str, &'a Value)>> {
    let mut matched = None;
    for chat in list {
        match chat["type"].as_str() {
            Some("dm") => {}
            Some("group" | "epic_party") => continue,
            _ => return Err(INVALID),
        }
        let members = chat["members"].as_array().ok_or(INVALID)?;
        if !members.iter().any(|m| m == peer) {
            continue;
        }
        // Never mistake an ambiguous or malformed existing DM for a
        // missing conversation: that would silently switch POST routes.
        if matched.is_some() || members.len() != 2 || !members.iter().any(|m| m == owner) {
            return Err(INVALID);
        }
        if hidden(chat) || chat["isActive"] != true || chat.get("active").is_some_and(|v| v != true)
        {
            return Err(ACCESS);
        }
        let id = chat["conversationId"]
            .as_str()
            .filter(|s| opaque(s))
            .ok_or(INVALID)?;
        matched = Some((id, chat));
    }
    Ok(matched)
}

fn dm<'a>(list: &'a [Value], owner: &str, peer: &str) -> Result<Option<&'a str>> {
    Ok(direct(list, owner, peer)?.map(|(id, _)| id))
}

// Share only the HTTPS pool. No cookie store or default account headers.
// Each read or write attaches its own authorization to a single request.
pub(super) fn client() -> Result<Client> {
    static POOL: std::sync::OnceLock<Client> = std::sync::OnceLock::new();
    if let Some(client) = POOL.get() {
        return Ok(client.clone());
    }
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(8))
        .pool_max_idle_per_host(3)
        .build()
        .map_err(|_| NETWORK)?;
    Ok(POOL.get_or_init(|| client).clone())
}

fn social(request: RequestBuilder) -> RequestBuilder {
    request
        .header("X-Epic-Agent", "epic-social")
        .header("Content-Type", "application/json")
}

fn conversation_request(client: &Client, owner: &str) -> RequestBuilder {
    social(client.get(format!(
        "{CHAT}/users/{owner}/conversations?includeLastMessage=false&sortBy=lastActivity&limit=20"
    )))
}

fn conversations(page: &Value) -> Result<&[Value]> {
    page["conversations"]
        .as_array()
        .filter(|l| l.len() <= 20)
        .map(Vec::as_slice)
        .ok_or(INVALID)
}

async fn conversation(
    client: &Client,
    token: &str,
    owner: &str,
    peer: &str,
) -> Result<Option<String>> {
    // Only fetch membership and cursors. No previews of other people's DMs.
    let mut seen = HashSet::new();
    let mut cursor = None::<String>;
    for _ in 0..10 {
        let mut req = conversation_request(client, owner);
        if let Some(after) = &cursor {
            req = req.query(&[("lastActivityBefore", after)]);
        }
        let page = get(req, token).await?;
        let list = conversations(&page)?;
        if let Some(id) = dm(list, owner, peer)? {
            return Ok(Some(id.to_owned()));
        }
        if (list.len() < 20 && page["hasNextPage"] != true) || page["hasNextPage"] == false {
            return Ok(None);
        }
        let next = list
            .last()
            .and_then(|v| v["lastActivityId"].as_str())
            .filter(|s| opaque(s))
            .ok_or(INVALID)?;
        if !seen.insert(next.to_owned()) {
            return Err(INVALID);
        }
        cursor = Some(next.to_owned());
    }
    Err("Диалог не найден среди последних 200 чатов Epic Games")
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Head {
    pub account: String,
    pub conversation: String,
    pub activity: String,
}

fn activity_ids(page: &Value, owner: &str) -> Result<Vec<Head>> {
    let list = conversations(page)?;
    if !page["errorCode"].is_null()
        || !page["error"].is_null()
        || (!page["errors"].is_null() && !page["errors"].as_array().is_some_and(Vec::is_empty))
        || page.get("hasNextPage").is_some_and(|v| !v.is_boolean())
        || (list.is_empty() && page["hasNextPage"] == true)
    {
        return Err(INVALID);
    }
    let mut heads = Vec::new();
    for (index, chat) in list.iter().enumerate() {
        match chat["type"].as_str() {
            Some("dm") => {}
            Some("group" | "epic_party") => continue,
            _ => return Err(INVALID),
        }
        let [a, b] = chat["members"].as_array().ok_or(INVALID)?.as_slice() else {
            continue;
        };
        let Some((a, b)) = a.as_str().zip(b.as_str()) else {
            continue;
        };
        let (mine, peer) = if a.eq_ignore_ascii_case(owner) {
            (a, b)
        } else {
            (b, a)
        };
        if !authorized(Some(mine), owner, peer) {
            continue;
        }
        let Ok(Some((id, _))) = direct(std::slice::from_ref(chat), mine, peer) else {
            continue;
        };
        let Some(activity) = chat["lastActivityId"].as_str().filter(|s| opaque(s)) else {
            continue;
        };
        // Check the whole bounded page, including inactive duplicates. Never
        // choose one of two identities just because it happened to come first.
        if list.iter().enumerate().any(|(i, other)| {
            if i == index {
                return false;
            }
            other["conversationId"] == id
                || other["lastActivityId"] == activity
                || (other["type"] == "dm"
                    && other["members"].as_array().is_some_and(|members| {
                        members
                            .iter()
                            .filter_map(Value::as_str)
                            .any(|s| s.eq_ignore_ascii_case(peer))
                    }))
        }) {
            continue;
        }
        heads.push(Head {
            account: peer.to_ascii_lowercase(),
            conversation: id.to_owned(),
            activity: activity.to_owned(),
        });
    }
    Ok(heads)
}

/// One page of scheduling hints only. Reading a DM still requires current
/// friendship, permission and an independently verified conversation.
pub(crate) async fn changed_heads(api: &EpicGames, owner: &str) -> Result<Vec<Head>> {
    let session = api.user_details();
    if !epic_id(owner)
        || !session
            .account_id
            .as_deref()
            .is_some_and(|id| id.eq_ignore_ascii_case(owner))
    {
        return Err(ACCESS);
    }
    let token = session
        .access_token()
        .filter(|s| !s.is_empty())
        .ok_or(ACCESS)?;
    let owner = owner.to_ascii_lowercase();
    allow_read()?;
    tokio::time::timeout(Duration::from_secs(16), async {
        let client = client()?;
        if policy::current(&client, token, &owner)
            .await?
            .filter
            .is_some()
        {
            return Err(FILTERED);
        }
        allow_read()?;
        let page = get(conversation_request(&client, &owner), token).await?;
        activity_ids(&page, &owner)
    })
    .await
    .map_err(|_| NETWORK)?
}

/// Always re-resolve the active two-person conversation. An old cursor
/// must never carry a read over to a replacement conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub conversation: String,
    pub before: String,
}

#[derive(Default)]
pub(crate) struct Page {
    pub conversation: Option<String>,
    pub rows: Vec<Row>,
    pub older: Option<Cursor>,
}

fn message_url(owner: &str, id: &str, older: Option<&Cursor>) -> Result<String> {
    let mut url =
        format!("{CHAT}/conversations/{id}/messages?requestingAccountId={owner}&limit=30");
    if let Some(cursor) = older {
        if cursor.conversation != id || !opaque(&cursor.before) {
            return Err(INVALID);
        }
        url.push_str("&before=");
        url.push_str(&cursor.before);
    }
    Ok(url)
}

fn next_cursor(
    history: &Value,
    id: &str,
    previous: Option<&Cursor>,
    now: u64,
) -> Result<Option<Cursor>> {
    if history["hasNextPage"] != true {
        return Ok(None);
    }
    let Some(event) = messages(history, id)?.last() else {
        return Ok(None);
    };
    if event.get("conversationId").is_some_and(|c| c != id) {
        return Err(INVALID);
    }
    if let Some(t) = event["createdAt"].as_str().and_then(timestamp) {
        if now.saturating_sub(t) > 30 * 86400 {
            return Ok(None);
        }
    }
    let Some(before) = event["msgId"].as_str().filter(|v| opaque(v)) else {
        return Ok(None);
    };
    if previous.is_some_and(|p| p.before == before) {
        return Ok(None);
    }
    Ok(Some(Cursor {
        conversation: id.to_owned(),
        before: before.to_owned(),
    }))
}

// A transient outage may keep a previously verified page visible. It must
// never mask a simultaneous access denial or a newly required text check.
fn read_policy(
    friend: Result<()>,
    settings: Result<policy::Policy>,
    consent: bool,
) -> Result<policy::Policy> {
    match (friend, settings) {
        (Err(error), _) if !retryable(error) => Err(error),
        (_, Err(error)) => Err(error),
        (Err(_), Ok(p)) if p.filter.is_some() && !consent => Err(FILTERED),
        (Err(error), _) => Err(error),
        (Ok(()), Ok(policy)) => Ok(policy),
    }
}

async fn fetch(
    api: &EpicGames,
    token: &str,
    owner: &str,
    peer: &str,
    consent: bool,
    older: Option<Cursor>,
) -> Result<Page> {
    let client = client()?;
    // Both checks concern the owner's current account. Finish both before
    // touching a DM.
    let (friend, policy) = futures_util::future::join(
        super::epic_social::confirmed_friend(api, owner, peer),
        policy::current(&client, token, owner),
    )
    .await;
    let policy = read_policy(friend, policy, consent)?;
    let Some(id) = conversation(&client, token, owner, peer).await? else {
        return if older.is_some() {
            Err(ACCESS)
        } else {
            Ok(Page::default())
        };
    };
    if policy.filter.is_some() && !consent {
        return Err(FILTERED);
    }
    let req = social(client.get(message_url(owner, &id, older.as_ref())?));
    let history = get(req, token).await?;
    let now = crate::library::now();
    let next = next_cursor(&history, &id, older.as_ref(), now)?;
    if !messages(&history, &id)?
        .iter()
        .any(|v| v["type"] == NEW_MESSAGE)
    {
        return Ok(Page {
            conversation: Some(id),
            older: next,
            rows: Vec::new(),
        });
    }
    let keys = get(client.get(KEYS), token).await?;
    // At exactly 30 messages the first direct message can land at the edge
    // of the page, with only Epic's conversation-start event behind it.
    let prior = if let Some(cursor) = boundary(&history, &keys, &id, owner, peer, now) {
        let req = social(client.get(format!(
            "{CHAT}/conversations/{id}/messages?requestingAccountId={owner}&limit=1&before={cursor}"
        )));
        Some(get(req, token).await?)
    } else {
        None
    };
    let rows = rows(&history, &keys, &id, owner, peer, now, prior.as_ref())?;
    let rows = if let Some(filter) = policy.filter {
        filter.history(&client, token, rows).await?
    } else {
        rows
    };
    Ok(Page {
        conversation: Some(id),
        rows,
        older: if prior.is_some() { None } else { next },
    })
}

/// Filtered retrieval is only called on a separate click after disclosing
/// the text check. Each page requires its own consent.
pub(crate) async fn history(
    api: &EpicGames,
    owner: &str,
    peer: &str,
    consent: bool,
    older: Option<Cursor>,
) -> Result<Page> {
    let session = api.user_details();
    if !authorized(session.account_id.as_deref(), owner, peer) {
        return Err(ACCESS);
    }
    let token = session
        .access_token()
        .filter(|s| !s.is_empty())
        .ok_or(ACCESS)?;
    allow_read()?;
    tokio::time::timeout(
        Duration::from_secs(if consent { 32 } else { 16 }),
        fetch(
            api,
            token,
            &owner.to_ascii_lowercase(),
            &peer.to_ascii_lowercase(),
            consent,
            older,
        ),
    )
    .await
    .map_err(|_| NETWORK)?
}

fn authorized(id: Option<&str>, owner: &str, peer: &str) -> bool {
    epic_id(owner)
        && epic_id(peer)
        && !owner.eq_ignore_ascii_case(peer)
        && id.is_some_and(|id| id.eq_ignore_ascii_case(owner))
}

fn timestamp(value: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()?
        .timestamp()
        .try_into()
        .ok()
}

#[derive(Deserialize)]
struct Certificate {
    account_id: String,
    kid: String,
    key: String,
    expiration: String,
}

#[derive(Deserialize)]
struct Content {
    sid: String,
    rid: Option<String>,
    mid: String,
    msg: String,
    cty: String,
}

fn verified_certificate(jwt: &str, keys: &[Value], sender: &str, now: u64) -> Option<Certificate> {
    // First bind the session key to the Epic account. The service places
    // the key id in the claim set, not in the protected header.
    let (signed, sig) = jwt.rsplit_once('.')?;
    let (header, claims) = signed.split_once('.')?;
    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()?;
    if header["alg"] != "EdDSA" || header["typ"] != "JWT" || header.get("crit").is_some() {
        return None;
    }
    let cert: Certificate = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).ok()?).ok()?;
    if cert.account_id != sender || timestamp(&cert.expiration)? <= now || cert.kid.is_empty() {
        return None;
    }
    let key = keys
        .iter()
        .find(|k| k["kid"] == cert.kid && k["kty"] == "OKP" && k["crv"] == "Ed25519")?;
    UnparsedPublicKey::new(&ED25519, URL_SAFE_NO_PAD.decode(key["x"].as_str()?).ok()?)
        .verify(signed.as_bytes(), &URL_SAFE_NO_PAD.decode(sig).ok()?)
        .ok()?;
    Some(cert)
}

fn verified_content(event: &Value, keys: &[Value], sender: &str, now: u64) -> Option<Content> {
    let meta = &event["metadata"];
    let cert = verified_certificate(meta["Pub"].as_str()?, keys, sender, now)?;
    // The wire signature covers the base64 text including its terminating NUL.
    let body = event["message"]["body"].as_str()?;
    if body.len() > 32 * 1024 {
        return None;
    }
    UnparsedPublicKey::new(&ED25519, STANDARD.decode(&cert.key).ok()?)
        .verify(
            format!("{body}\0").as_bytes(),
            &STANDARD.decode(meta["Sig"].as_str()?).ok()?,
        )
        .ok()?;
    serde_json::from_slice(&STANDARD.decode(body).ok()?).ok()
}

fn messages<'a>(history: &'a Value, id: &str) -> Result<&'a [Value]> {
    if history.get("conversationId").is_some_and(|v| v != id) || hidden(history) {
        return Err(ACCESS);
    }
    history["page"]
        .as_array()
        .filter(|l| l.len() <= 30)
        .map(Vec::as_slice)
        .ok_or(INVALID)
}

fn boundary<'a>(
    history: &'a Value,
    keys: &Value,
    id: &str,
    owner: &str,
    peer: &str,
    now: u64,
) -> Option<&'a str> {
    if history["hasNextPage"] != true {
        return None;
    }
    let event = messages(history, id).ok()?.last()?;
    let sender = event["senderId"].as_str()?;
    if (sender != owner && sender != peer)
        || event["type"] != NEW_MESSAGE
        || hidden(event)
        || hidden(&event["message"])
    {
        return None;
    }
    let keys = keys["keys"].as_array().filter(|v| v.len() <= 64)?;
    if verified_content(event, keys, sender, now)?.rid.is_some() {
        return None;
    }
    event["msgId"].as_str().filter(|s| opaque(s))
}

fn rows(
    history: &Value,
    keys: &Value,
    id: &str,
    owner: &str,
    peer: &str,
    now: u64,
    prior: Option<&Value>,
) -> Result<Vec<Row>> {
    let events = messages(history, id)?;
    let keys = keys["keys"]
        .as_array()
        .filter(|l| l.len() <= 64)
        .ok_or(VERIFY)?;
    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut first = history["hasNextPage"] == false;
    if let Some(prior) = prior {
        let [start] = messages(prior, id)? else {
            return Err(VERIFY);
        };
        first = history["hasNextPage"] == true
            && prior["hasNextPage"] == false
            && start["type"] == "social.chat.v1.REPORTABILITY_CHANGE"
            && start["system"] == true
            && !hidden(start)
            && start.get("conversationId").is_none_or(|v| v == id);
    }
    for event in events.iter().rev() {
        if event["type"] != NEW_MESSAGE {
            continue;
        }
        // The very first DM can predate its conversation id. Only permit
        // that format on the oldest row of a complete, authenticated page.
        let initial = std::mem::take(&mut first);
        if hidden(event) || hidden(&event["message"]) || event["system"] == true {
            continue;
        }
        let sender = event["senderId"].as_str().ok_or(VERIFY)?;
        if sender != peer && sender != owner || event.get("conversationId").is_some_and(|v| v != id)
        {
            return Err(VERIFY);
        }
        let time = event["createdAt"]
            .as_str()
            .and_then(timestamp)
            .ok_or(INVALID)?;
        if time > now.saturating_add(300) || now.saturating_sub(time) > 30 * 86400 {
            continue;
        }
        let item = verified_content(event, keys, sender, now).ok_or(VERIFY)?;
        let msg = event["msgId"]
            .as_str()
            .filter(|s| opaque(s))
            .ok_or(INVALID)?;
        if item.sid != sender
            || item.rid.as_deref().map_or(!initial, |rid| rid != id)
            || item.cty != "Persistent"
            || item.mid.is_empty()
            || event
                .get("sourceMsgId")
                .is_some_and(|s| s != item.mid.as_str())
        {
            return Err(VERIFY);
        }
        if item.msg.trim().is_empty()
            || item.msg.len() > 8192
            || item
                .msg
                .contains(|c: char| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            || !seen.insert((sender, item.mid))
            || results.iter().any(|r: &Row| r.id == msg)
        {
            continue;
        }
        results.push(Row {
            id: msg.to_owned(),
            sent: sender == owner,
            timestamp: time,
            text: item.msg,
        });
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    const OWNER: &str = "11111111111111111111111111111111";
    const PEER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const DM: &str = "DirectConversation12";
    const WHEN: &str = "2026-03-01T10:15:32.421Z";

    fn key(seed: u8) -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
    }

    fn keys() -> Value {
        json!({"keys":[{"kid":"test","kty":"OKP","crv":"Ed25519",
            "x":URL_SAFE_NO_PAD.encode(key(1).public_key().as_ref())}]})
    }

    #[test]
    fn chat_retry_after_accepts_server_dates_and_delta_seconds() {
        assert_eq!(retry_at(" 120 ", 100), Some(220));
        assert_eq!(retry_at("Thu, 01 Jan 1970 00:03:40 GMT", 100), Some(220));
        assert_eq!(retry_at("invalid", 100), None);
        assert_eq!(retry_at(&u64::MAX.to_string(), 100), None);
    }

    #[test]
    fn shared_pool_has_no_account_defaults_and_never_asks_for_previews() {
        use reqwest::header::{AUTHORIZATION, COOKIE};
        for token in ["first", "second"] {
            let client = client().unwrap();
            let req = request(conversation_request(&client, OWNER), token)
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(req.method(), reqwest::Method::GET);
            assert!(req
                .url()
                .query_pairs()
                .any(|(name, value)| { name == "includeLastMessage" && value == "false" }));
            assert!(req.body().is_none());
            assert_eq!(
                req.headers()[AUTHORIZATION].to_str().unwrap(),
                format!("Bearer {token}")
            );
            let clean = client.get(KEYS).build().unwrap();
            assert!(clean.headers().get(AUTHORIZATION).is_none());
            assert!(clean.headers().get(COOKIE).is_none());
        }
    }

    #[test]
    fn scheduling_includes_unopened_direct_chats_in_page_order_without_previews() {
        let chat = json!({"type":"dm","isActive":true,"members":[PEER.to_uppercase(),OWNER],
            "conversationId":DM,"lastActivityId":"Recent1","lastMessage":{"text":"ignored"}});
        let other = json!({"type":"dm","isActive":true,"members":[OWNER,OTHER],
            "conversationId":"OtherDM","lastActivityId":"Recent2"});
        let group = json!({"type":"group","members":[OWNER,PEER,OTHER]});
        let page = json!({"conversations":[other, group, chat, {"type":"epic_party"}],
            "hasNextPage":true});
        assert_eq!(
            activity_ids(&page, OWNER).unwrap(),
            [
                Head {
                    account: OTHER.into(),
                    conversation: "OtherDM".into(),
                    activity: "Recent2".into(),
                },
                Head {
                    account: PEER.into(),
                    conversation: DM.into(),
                    activity: "Recent1".into(),
                },
            ]
        );
    }

    #[test]
    fn scheduling_rejects_hidden_foreign_and_ambiguous_heads() {
        let chat = json!({"type":"dm","isActive":true,"members":[PEER,OWNER],
            "conversationId":DM,"lastActivityId":"Recent1"});
        for (field, invalid) in [
            ("isActive", json!(false)),
            ("active", json!(false)),
            ("blocked", json!(true)),
            ("isHidden", json!(true)),
            ("deletedAt", json!(WHEN)),
            ("type", json!("group")),
            ("members", json!([OWNER, PEER, OTHER])),
            ("members", json!([PEER, OTHER])),
            ("members", json!([OWNER, OWNER])),
            ("members", json!([OWNER, "bad"])),
            ("conversationId", json!("bad/value")),
            ("lastActivityId", json!("bad/value")),
        ] {
            let mut item = chat.clone();
            item[field] = invalid;
            assert_eq!(activity_ids(&json!({"conversations":[item]}), OWNER), Ok(vec![]));
        }
        for duplicate in [
            chat.clone(),
            json!({"type":"dm","isActive":false,"members":[OWNER,PEER.to_uppercase()],
                "conversationId":"OtherDM","lastActivityId":"Recent2"}),
            json!({"type":"dm","isActive":true,"members":[OWNER,OTHER],
                "conversationId":DM,"lastActivityId":"Recent2"}),
            json!({"type":"dm","isActive":true,"members":[OWNER,OTHER],
                "conversationId":"OtherDM","lastActivityId":"Recent1"}),
        ] {
            let page = json!({"conversations":[chat, duplicate]});
            assert_eq!(activity_ids(&page, OWNER), Ok(vec![]));
        }
    }

    #[test]
    fn scheduling_distinguishes_empty_conversations_from_invalid_pages() {
        assert_eq!(activity_ids(&json!({"conversations":[]}), OWNER), Ok(vec![]));
        for page in [
            json!({}),
            json!({"conversations":[],"errorCode":"denied"}),
            json!({"conversations":[],"errors":[{"message":"denied"}]}),
            json!({"conversations":[],"hasNextPage":true}),
            json!({"conversations":[null]}),
            json!({"conversations":[{"type":"dm"}]}),
            json!({"conversations":[{"type":"unknown"}]}),
            json!({"conversations":vec![json!({"type":"group"});21]}),
        ] {
            assert_eq!(activity_ids(&page, OWNER), Err(INVALID));
        }
    }

    #[test]
    fn concurrent_timeout_cannot_hide_a_denial_or_new_filter() {
        assert!(matches!(
            read_policy(Err(NETWORK), Err(policy::DISABLED), false),
            Err(policy::DISABLED)
        ));
        assert!(matches!(
            read_policy(Err(ACCESS), Err(NETWORK), false),
            Err(ACCESS)
        ));
        let settings = || {
            Ok(policy::Policy {
                filter: Some(policy::Filter::Both),
                report: false,
            })
        };
        assert!(matches!(
            read_policy(Err(NETWORK), settings(), false),
            Err(FILTERED)
        ));
        assert!(matches!(
            read_policy(Err(NETWORK), settings(), true),
            Err(NETWORK)
        ));
        assert!(matches!(
            read_policy(Err(RATE_LIMIT), settings(), false),
            Err(FILTERED)
        ));
        assert!(matches!(
            read_policy(Err(RATE_LIMIT), Err(policy::DISABLED), false),
            Err(policy::DISABLED)
        ));
        assert!(retryable(RATE_LIMIT) && !retryable(ACCESS));
        assert!(access_denied(policy::DISABLED) && access_denied(FILTERED));
        assert!(rate_limited(
            status(StatusCode::TOO_MANY_REQUESTS).unwrap_err()
        ));
        assert!(!rate_limited(NETWORK));
    }

    #[test]
    fn older_pages_use_the_last_event_id_and_stop_at_a_retention_or_cursor_boundary() {
        let stamp = timestamp(WHEN).unwrap();
        let mut history =
            json!({"hasNextPage":true,"page":[{"msgId":"a"},{"msgId":"last","createdAt":WHEN}]});
        let c = next_cursor(&history, DM, None, stamp).unwrap().unwrap();
        assert!(message_url(OWNER, DM, Some(&c))
            .unwrap()
            .ends_with("&before=last"));
        assert!(message_url(OWNER, "other", Some(&c)).is_err());
        assert!(next_cursor(&history, DM, Some(&c), stamp)
            .unwrap()
            .is_none());
        assert!(next_cursor(&history, DM, None, stamp + 31 * 86400)
            .unwrap()
            .is_none());
        history["page"][1]["msgId"] = json!("x&limit=200");
        assert!(next_cursor(&history, DM, None, stamp).unwrap().is_none());
        history["page"][1]["conversationId"] = json!("other");
        assert!(next_cursor(&history, DM, None, stamp).is_err());
    }

    fn signed(sender: &str, recipient: Option<&str>, id: &str) -> Value {
        let pair = key(2);
        let claims = json!({
            "account_id": sender, "key": STANDARD.encode(pair.public_key().as_ref()),
            "kid":"test","expiration":"2026-05-01T10:15:32.421000000Z"
        });
        let header = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"EdDSA"}"#);
        let cert = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
        let auth = URL_SAFE_NO_PAD.encode(key(1).sign(cert.as_bytes()).as_ref());
        let mut content = json!({"sid":sender,"mid":id,"msg":"Привет!","cty":"Persistent"});
        if let Some(rid) = recipient {
            content["rid"] = json!(rid);
        }
        let body = STANDARD.encode(content.to_string());
        let sig = STANDARD.encode(pair.sign(format!("{body}\0").as_bytes()).as_ref());
        json!({
            "type": NEW_MESSAGE, "senderId":sender, "msgId":id, "createdAt":WHEN,
            "metadata":{"Pub":format!("{cert}.{auth}"),"Sig":sig,"TmV":"2"},
            "message":{"body":body}
        })
    }

    fn read(page: Vec<Value>) -> Result<Vec<Row>> {
        let history = json!({"page":page,"hasNextPage":false});
        rows(
            &history,
            &keys(),
            DM,
            OWNER,
            PEER,
            timestamp(WHEN).unwrap(),
            None,
        )
    }

    #[test]
    fn initial_dm_at_history_boundary_requires_verified_start_marker() {
        let now = timestamp(WHEN).unwrap();
        let mut page: Vec<_> = (1..30)
            .map(|i| signed(OWNER, Some(DM), &format!("m{i}")))
            .collect();
        let mut history = json!({"page":page,"hasNextPage":true});
        assert!(boundary(&history, &keys(), DM, OWNER, PEER, now).is_none());
        page.push(signed(PEER, None, "initial"));
        history["page"] = json!(page);
        assert_eq!(
            boundary(&history, &keys(), DM, OWNER, PEER, now),
            Some("initial")
        );
        let mut prior = json!({"page":[{"type":"social.chat.v1.REPORTABILITY_CHANGE","system":true}],"hasNextPage":false});
        let read = |prior: &Value| rows(&history, &keys(), DM, OWNER, PEER, now, Some(prior));
        assert_eq!(read(&prior).unwrap().len(), 30);
        prior["hasNextPage"] = json!(true);
        assert!(read(&prior).is_err());
        prior["hasNextPage"] = json!(false);
        prior["page"][0] = signed(OWNER, Some(DM), "earlier");
        assert!(read(&prior).is_err());
    }

    #[test]
    fn only_a_current_owner_and_a_two_member_active_dm_are_eligible() {
        assert!(authorized(Some(OWNER), OWNER, PEER));
        assert!(!authorized(None, OWNER, PEER));
        assert!(!authorized(Some(PEER), OWNER, PEER));
        assert!(!authorized(Some(OWNER), OWNER, OWNER));
        assert!(!authorized(Some(OWNER), OWNER, "../../"));
        let mut chat =
            json!({"type":"dm","isActive":true,"members":[PEER,OWNER],"conversationId":DM});
        let select = |value: &Value| {
            dm(std::slice::from_ref(value), OWNER, PEER).map(|id| id.map(str::to_owned))
        };
        assert_eq!(select(&chat).unwrap().as_deref(), Some(DM));
        assert!(dm(&[chat.clone(), chat.clone()], OWNER, PEER).is_err());
        for (field, invalid) in [
            ("isActive", json!(false)),
            ("blocked", json!(true)),
            ("deleted", json!(true)),
            ("conversationId", json!("../../")),
        ] {
            let mut item = chat.clone();
            item[field] = invalid;
            assert!(select(&item).is_err());
        }
        chat["members"] = json!([OWNER, OTHER]);
        assert_eq!(select(&chat), Ok(None));
        chat["members"] = json!([OWNER, PEER, OTHER]);
        assert!(select(&chat).is_err());
        chat["type"] = json!("group");
        chat["members"] = json!([OWNER, PEER]);
        assert_eq!(select(&chat), Ok(None));
    }

    #[test]
    fn only_verified_recent_messages_are_shown_oldest_first() {
        let original = signed(PEER, None, "A");
        let reply = signed(OWNER, Some(DM), "B");
        let mut removed = signed(PEER, Some(DM), "C");
        removed["isDeleted"] = json!(true);
        let mut old = signed(PEER, Some(DM), "D");
        old["createdAt"] = json!("2025-01-01T00:00:00Z");
        let messages = read(vec![
            removed,
            reply.clone(),
            reply,
            original,
            old.clone(),
            json!({"type":"social.chat.v1.REPORTABILITY_CHANGE","system":true}),
        ]);
        // A missing recipient is disallowed when an earlier message exists.
        assert!(matches!(messages, Err(VERIFY)));
        let result = read(vec![
            signed(OWNER, Some(DM), "B"),
            signed(OWNER, Some(DM), "B"),
            signed(PEER, None, "A"),
            json!({"system":true}),
        ])
        .unwrap();
        assert_eq!(result.len(), 2);
        assert!(!result[0].sent && result[1].sent);
        assert_eq!(result[0].text, "Привет!");
        assert_eq!(result[0].timestamp, timestamp(WHEN).unwrap());
        old["isBlocked"] = json!(true);
        assert!(read(vec![old]).unwrap().is_empty());
    }

    #[test]
    fn mismatched_identity_conversation_or_signature_never_renders() {
        let event = signed(PEER, Some(DM), "A");
        for mut invalid in [
            signed(OTHER, Some(DM), "B"),
            signed(PEER, Some("OtherDM"), "C"),
            {
                let mut e = event.clone();
                e["message"]["body"] = json!("dGVzdA==");
                e
            },
            {
                let mut e = event.clone();
                e["metadata"]["Sig"] = json!("");
                e
            },
            {
                let mut e = event.clone();
                e["senderId"] = json!(OWNER);
                e
            },
            {
                let mut e = event.clone();
                e["conversationId"] = json!("OtherDM");
                e
            },
        ] {
            assert!(matches!(read(vec![invalid.clone()]), Err(VERIFY)));
            invalid["deleted"] = json!(true);
            assert!(read(vec![invalid]).unwrap().is_empty());
        }
        let now = timestamp(WHEN).unwrap();
        let mut wrong_keys = keys();
        wrong_keys["keys"][0]["x"] = json!(URL_SAFE_NO_PAD.encode(key(3).public_key().as_ref()));
        assert!(
            verified_content(&event, wrong_keys["keys"].as_array().unwrap(), PEER, now).is_none()
        );
        assert!(verified_content(
            &event,
            keys()["keys"].as_array().unwrap(),
            PEER,
            now + 90 * 86400
        )
        .is_none());
    }

    #[test]
    fn permission_errors_and_malformed_pages_are_not_empty_history() {
        assert!(transient(status(StatusCode::GATEWAY_TIMEOUT).unwrap_err()));
        for error in [
            ACCESS,
            INVALID,
            VERIFY,
            FILTERED,
            status(StatusCode::TOO_MANY_REQUESTS).unwrap_err(),
        ] {
            assert!(!transient(error));
        }
        assert_eq!(status(StatusCode::UNAUTHORIZED), Err(ACCESS));
        assert_eq!(status(StatusCode::FORBIDDEN), Err(ACCESS));
        assert!(status(StatusCode::FOUND).is_err());
        assert!(messages(&json!({"page":[], "conversationId":"OtherDM"}), DM).is_err());
        assert!(messages(&json!({}), DM).is_err());
        assert!(messages(&json!({"page":vec![json!({});31]}), DM).is_err());
    }
}
