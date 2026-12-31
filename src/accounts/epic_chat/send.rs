//! One explicit send from one account. No background queue, implicit session
//! upgrade, receipt updates, retry of a POST, or fallback to another route.
use super::*;
use ring::{
    digest::{self, SHA256},
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use serde::Serialize;
use serde_json::json;
use std::{
    sync::{Arc, Weak},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Mutex, time::timeout};

const REGISTER: &str =
    "https://publickey-service-prod.ecbc.live.use1a.on.epicgames.com/publickey/v2/publickey/";
const SIGNING: &str = "Epic Games не подтвердила ключ для подписи сообщений";
const UNKNOWN: &str = "Доставка не подтверждена. Обновите историю перед повторной отправкой";
pub(crate) const BUSY: &str = "Дождитесь завершения предыдущей отправки";
pub(crate) const MAX_CHARS: usize = 256;

struct Signer {
    pair: Ed25519KeyPair,
    jwt: String,
    expires: u64,
}

impl Signer {
    fn checked(
        pair: Ed25519KeyPair,
        registration: Value,
        keys: &Value,
        owner: &str,
        now: u64,
    ) -> Result<Self> {
        let jwt = registration["jwt"].as_str().ok_or(SIGNING)?;
        let keys = keys["keys"]
            .as_array()
            .filter(|l| l.len() <= 64)
            .ok_or(SIGNING)?;
        let cert = verified_certificate(jwt, keys, owner, now + 30).ok_or(SIGNING)?;
        let expires = timestamp(&cert.expiration).ok_or(SIGNING)?;
        if cert.key != STANDARD.encode(pair.public_key().as_ref())
            || registration["key"] != cert.key
            || registration["account_id"] != owner
            || registration["kid"] != cert.kid
        {
            return Err(SIGNING);
        }
        Ok(Self {
            pair,
            jwt: jwt.to_owned(),
            expires,
        })
    }

    async fn register(client: &Client, token: &str, owner: &str) -> Result<Self> {
        let bytes = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| SIGNING)?;
        let pair = Ed25519KeyPair::from_pkcs8(bytes.as_ref()).map_err(|_| SIGNING)?;
        let keys = get(client.get(KEYS), token).await?;
        let body = json!({"algorithm":"ed25519","key":STANDARD.encode(pair.public_key().as_ref())});
        let req = client
            .post(REGISTER)
            .header("Content-Type", "application/json")
            .body(body.to_string());
        let response = request(req, token)?.send().await.map_err(|_| SIGNING)?;
        if response.status() != StatusCode::CREATED {
            status(response.status())?;
        }
        Self::checked(
            pair,
            payload(response).await?,
            &keys,
            owner,
            crate::library::now(),
        )
    }
}

#[derive(Serialize)]
struct Body<'a> {
    mid: &'a str,
    sid: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    rid: Option<&'a str>,
    msg: &'a str,
    tst: u64,
    seq: u32,
    rec: bool,
    mts: [(); 0],
    cty: &'static str,
}

impl Body<'_> {
    fn signed(&self, signer: &Signer) -> Result<String> {
        let body = STANDARD.encode(serde_json::to_vec(self).map_err(|_| SIGNING)?);
        let sig = signer.pair.sign(format!("{body}\0").as_bytes());
        Ok(json!({
            "message":{"body":body},
            "metadata":{"Pub":signer.jwt,"Sig":STANDARD.encode(sig.as_ref()),"TmV":"2"}
        })
        .to_string())
    }

    fn url(&self, peer: &str) -> String {
        let (owner, mid) = (self.sid, self.mid);
        match self.rid {
            Some(id) => format!(
                "{CHAT}/conversations/{id}/messages?fromAccountId={owner}&sourceMsgId={mid}"
            ),
            None => format!("{CHAT}/dm/{owner}/{peer}?sourceMsgId={mid}"),
        }
    }

    fn receipt(&self, response: &Value, peer: &str, now: u64) -> Result<Row> {
        let id = response["msgId"]
            .as_str()
            .filter(|id| opaque(id))
            .ok_or(UNKNOWN)?;
        let target = response["conversationId"]
            .as_str()
            .filter(|id| opaque(id))
            .ok_or(UNKNOWN)?;
        let timestamp = response["createdAt"]
            .as_str()
            .and_then(timestamp)
            .ok_or(UNKNOWN)?;
        if now.abs_diff(timestamp) > 300
            || self.rid.is_some_and(|id| id != target)
            || [
                ("fromAccountId", self.sid),
                ("senderId", self.sid),
                ("toAccountId", peer),
                ("sourceMsgId", self.mid),
            ]
            .iter()
            .any(|(key, expected)| {
                response
                    .get(key)
                    .is_some_and(|v| v.as_str() != Some(*expected))
            })
            || hidden(response)
        {
            return Err(UNKNOWN);
        }
        Ok(Row {
            id: id.to_owned(),
            sent: true,
            timestamp,
            text: self.msg.to_owned(),
        })
    }
}

pub(crate) fn text(value: &str) -> Result<&str> {
    let value = value.trim();
    if value.is_empty()
        || value.encode_utf16().count() > MAX_CHARS
        || value.contains(|c: char| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        Err("Проверьте длину и символы сообщения")
    } else {
        Ok(value)
    }
}

#[derive(Default)]
struct State {
    signer: Option<Signer>,
    // Keep only transient digests, including when a task is cancelled mid-POST.
    recent: Vec<([u8; 32], Instant)>,
}

impl State {
    fn begin(&mut self, peer: &str, msg: &str) -> Result<[u8; 32]> {
        let mut digest = digest::Context::new(&SHA256);
        digest.update(peer.as_bytes());
        digest.update(msg.as_bytes());
        let key = digest.finish().as_ref().try_into().map_err(|_| INVALID)?;
        self.recent.retain(|(_, until)| *until > Instant::now());
        if self.recent.iter().any(|(id, _)| id == &key) {
            return Err("Сообщение уже отправлялось. Сначала обновите историю");
        }
        Ok(key)
    }
}

#[derive(Clone)]
pub(crate) struct Sender {
    session: Weak<EpicGames>,
    state: Arc<Mutex<State>>,
}

impl Sender {
    pub(crate) fn new(api: &Arc<EpicGames>) -> Self {
        Self {
            session: Arc::downgrade(api),
            state: Arc::default(),
        }
    }

    pub(crate) fn matches(&self, api: &Arc<EpicGames>) -> bool {
        self.session.ptr_eq(&Arc::downgrade(api))
    }

    pub(crate) async fn send(
        &self,
        api: &Arc<EpicGames>,
        owner: &str,
        peer: &str,
        msg: &str,
    ) -> Result<Row> {
        let mut state = self.state.try_lock().map_err(|_| BUSY)?;
        let session = api.user_details();
        if !self.matches(api) || !authorized(session.account_id.as_deref(), owner, peer) {
            return Err(ACCESS);
        }
        let token = session
            .access_token()
            .filter(|s| !s.is_empty())
            .ok_or(ACCESS)?;
        let owner = owner.to_ascii_lowercase();
        let peer = peer.to_ascii_lowercase();
        let msg = text(msg)?;
        let key = state.begin(&peer, msg)?;
        let client = client()?;
        let (thread, report, checked) = timeout(Duration::from_secs(22), async {
            super::super::epic_social::confirmed_friend(api, &owner, &peer).await?;
            let policy = policy::current(&client, token, &owner).await?;
            let thread = conversation(&client, token, &owner, &peer).await?;
            let checked = if let Some(filter) = policy.filter {
                let filtered = filter.check(&client, token, msg).await?;
                Some(text(&filtered)?.to_owned())
            } else {
                None
            };
            if !state
                .signer
                .as_ref()
                .is_some_and(|s| s.expires > crate::library::now() + 30)
            {
                state.signer = Some(Signer::register(&client, token, &owner).await?);
            }
            Ok::<_, &'static str>((thread, policy.report, checked))
        })
        .await
        .map_err(|_| NETWORK)??;

        let body = Body {
            mid: &request_id()?,
            sid: &owner,
            rid: thread.as_deref(),
            msg: checked.as_deref().unwrap_or(msg),
            tst: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| INVALID)?
                .as_millis() as u64,
            seq: 1,
            rec: report,
            mts: [],
            cty: "Persistent",
        };
        let signed = body.signed(state.signer.as_ref().ok_or(SIGNING)?)?;
        let req = request(social(client.post(body.url(&peer))).body(signed), token)?;
        // A cancelled or timed-out request may already have reached Epic.
        // Reserve the digest before the only transmission, never silently retry.
        state
            .recent
            .push((key, Instant::now() + Duration::from_secs(60)));
        let response = req.send().await.map_err(|_| UNKNOWN)?;
        let code = response.status();
        if code != StatusCode::CREATED {
            if matches!(
                code,
                StatusCode::UNAUTHORIZED
                    | StatusCode::FORBIDDEN
                    | StatusCode::TOO_MANY_REQUESTS
                    | StatusCode::NOT_FOUND
            ) {
                state.recent.pop();
                status(code)?;
            }
            return Err(UNKNOWN);
        }
        let result = payload(response).await.map_err(|_| UNKNOWN)?;
        let row = body.receipt(&result, &peer, crate::library::now())?;
        if thread.is_none() {
            let actual = timeout(
                Duration::from_secs(8),
                conversation(&client, token, &owner, &peer),
            )
            .await
            .ok()
            .and_then(|r| r.ok())
            .flatten()
            .ok_or(UNKNOWN)?;
            if result["conversationId"] != actual {
                return Err(UNKNOWN);
            }
        }
        if let Some((_, until)) = state.recent.last_mut() {
            *until = Instant::now() + Duration::from_secs(2);
        }
        Ok(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "11111111111111111111111111111111";
    const FRIEND: &str = "22222222222222222222222222222222";
    const NOW: u64 = 1772360132;
    const DM: &str = "Existing123";
    const MID: &str = "442251cc-9a9b-421c-b355-215dc0cd5daa";

    fn body(thread: Option<&str>) -> Body<'_> {
        Body {
            sid: OWNER,
            mid: MID,
            rid: thread,
            msg: "Добрый вечер!",
            tst: NOW * 1000,
            seq: 1,
            rec: true,
            cty: "Persistent",
            mts: [],
        }
    }

    fn pair(seed: u8) -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
    }

    fn registered() -> (Value, Value) {
        let server = pair(1);
        let pubkey = STANDARD.encode(pair(2).public_key().as_ref());
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"EdDSA","typ":"JWT"}"#);
        let cert = json!({"account_id":OWNER,"kid":"chat","key":pubkey,"expiration":"2026-03-02T00:00:00Z"});
        let signed = format!("{header}.{}", URL_SAFE_NO_PAD.encode(cert.to_string()));
        let jwt = format!(
            "{signed}.{}",
            URL_SAFE_NO_PAD.encode(server.sign(signed.as_bytes()).as_ref())
        );
        let record = json!({"jwt":jwt,"key":pubkey,"account_id":OWNER,"kid":"chat"});
        let keys = json!({"keys":[{"crv":"Ed25519","kty":"OKP","kid":"chat",
            "x":URL_SAFE_NO_PAD.encode(server.public_key().as_ref())}]});
        (record, keys)
    }

    #[test]
    fn registration_requires_trusted_issuer_own_key_and_unexpired_certificate() {
        let (record, mut keys) = registered();
        assert!(Signer::checked(pair(3), record.clone(), &keys, OWNER, NOW).is_err());
        assert!(Signer::checked(pair(2), record.clone(), &keys, FRIEND, NOW).is_err());
        assert!(Signer::checked(pair(2), record.clone(), &keys, OWNER, NOW + 86400).is_err());
        keys["keys"][0]["x"] = json!(URL_SAFE_NO_PAD.encode(pair(4).public_key().as_ref()));
        assert!(Signer::checked(pair(2), record, &keys, OWNER, NOW).is_err());
    }

    #[test]
    fn direct_and_existing_chats_sign_exact_text_and_address() {
        let (record, keys) = registered();
        let signer = Signer::checked(pair(2), record, &keys, OWNER, NOW).unwrap();
        for thread in [None, Some(DM)] {
            let body = body(thread);
            let request: Value = serde_json::from_str(&body.signed(&signer).unwrap()).unwrap();
            let verified =
                verified_content(&request, keys["keys"].as_array().unwrap(), OWNER, NOW).unwrap();
            assert_eq!(verified.rid.as_deref(), thread);
            assert_eq!(verified.msg, body.msg);
            assert_eq!(verified.mid, MID);
            assert_eq!(verified.sid, OWNER);
            let raw: Value = serde_json::from_slice(
                &STANDARD
                    .decode(request["message"]["body"].as_str().unwrap())
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(raw["rec"], true);
            assert_eq!(raw.get("rid").is_some(), thread.is_some());
            let expected = match thread {
                None => format!("{CHAT}/dm/{OWNER}/{FRIEND}?sourceMsgId={MID}"),
                Some(id) => format!(
                    "{CHAT}/conversations/{id}/messages?fromAccountId={OWNER}&sourceMsgId={MID}"
                ),
            };
            assert_eq!(body.url(FRIEND), expected);
        }
    }

    #[test]
    fn acknowledgement_needs_a_remote_message_id_time_and_matching_thread() {
        let body = body(Some(DM));
        let mut receipt = json!({"conversationId":DM,"msgId":"Created123","createdAt":"2026-03-01T10:15:32.421Z"});
        let now = timestamp(receipt["createdAt"].as_str().unwrap()).unwrap();
        let delivered = body.receipt(&receipt, FRIEND, now).unwrap();
        assert_eq!(delivered.id, "Created123");
        assert_eq!(delivered.timestamp, now);
        assert!(delivered.sent);
        for key in [
            "conversationId",
            "createdAt",
            "senderId",
            "toAccountId",
            "sourceMsgId",
        ] {
            let mut changed = receipt.clone();
            changed[key] = json!("Other");
            assert!(matches!(body.receipt(&changed, FRIEND, now), Err(UNKNOWN)));
        }
        receipt["msgId"] = json!("");
        assert!(matches!(body.receipt(&receipt, FRIEND, now), Err(UNKNOWN)));
    }

    #[test]
    fn an_interrupted_post_cannot_be_duplicated_or_cross_sessions() {
        let session = Arc::new(EpicGames::new());
        let sender = Sender::new(&session);
        let clone = sender.clone();
        assert!(clone.matches(&session));
        assert!(!sender.matches(&Arc::new(EpicGames::new())));
        let mut state = sender.state.try_lock().unwrap();
        assert!(clone.state.try_lock().is_err());
        let key = state.begin(FRIEND, "test").unwrap();
        state
            .recent
            .push((key, Instant::now() + Duration::from_secs(60)));
        drop(state);
        let mut state = clone.state.try_lock().unwrap();
        assert!(state.begin(FRIEND, "test").is_err());
        assert!(state.begin(FRIEND, "new").is_ok());
        assert!(text(&"🎉".repeat(MAX_CHARS / 2)).is_ok());
        assert!(text(&"🎉".repeat(MAX_CHARS / 2 + 1)).is_err());
        assert!(text("   ").is_err() && text("bad\0text").is_err());
    }
}
