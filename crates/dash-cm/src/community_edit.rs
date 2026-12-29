//! Owner-only Steam Community profile forms. Ask the existing authenticated
//! CM connection for a short-lived access token. Neither the cookie nor the
//! CSRF value is exported, persisted, or sent to a caller-supplied URL.
use crate::{Connection, EMsg, Social};
use reqwest::{
    Client, RequestBuilder,
    header::{CACHE_CONTROL, COOKIE, HeaderValue, ORIGIN, REFERER},
    multipart::{Form, Part},
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{sync::Weak, time::Duration};
use steam_cm_protocol::{
    message::Packet,
    protobuf::{
        CAuthenticationAccessTokenGenerateForAppRequest as AccessRequest,
        CAuthenticationAccessTokenGenerateForAppResponse as AccessResponse, CMsgProtoBufHeader,
    },
    token::steamid_from_refresh_token,
};
use tokio::{
    sync::{Mutex, oneshot},
    time::timeout,
};
use zeroize::{Zeroize, Zeroizing};

const HOST: &str = "https://steamcommunity.com";
const AUTH_WAIT: Duration = Duration::from_secs(10);
const MAX_PAGE: usize = 4 * 1024 * 1024;
const MAX_RECEIPT: usize = 256 * 1024;
const MAX_TOKEN: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    Unavailable,
    Stale,
    Invalid,
    Rejected,
    Unconfirmed,
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy)]
pub enum Page {
    Info,
    Settings,
    Showcase,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Endpoint {
    General,
    Privacy,
    Group,
    Showcase,
    Collector { purchase: u64, slot: u8, app: u32 },
    ClearCollector { purchase: u64, slot: u8 },
}

impl Endpoint {
    // Valve's SetShowcaseConfig(2, purchase, slot, 0) uses params || {}.
    // Omit appid only for an explicit removal. Never treat a bad game ID as removal.
    fn collector_fields(self) -> Option<Vec<(&'static str, String)>> {
        let (purchase, slot, app) = match self {
            Self::Collector {
                purchase,
                slot,
                app,
            } => (purchase, slot, Some(app)),
            Self::ClearCollector { purchase, slot } => (purchase, slot, None),
            _ => return None,
        };
        let mut fields = vec![
            ("customization_type", "2".to_owned()),
            ("purchaseid", purchase.to_string()),
            ("slot", slot.to_string()),
        ];
        if let Some(app) = app {
            fields.push(("appid", app.to_string()));
        }
        Some(fields)
    }
}

// Keep the queued work independent of the lifetime of the user's login.
// The queued weak reference cannot extend the lifetime of the refresh token.
#[derive(Debug)]
pub(crate) struct Request {
    owner: u64,
    login: Weak<String>,
    lifetime: Weak<()>,
    reply: oneshot::Sender<Result<Zeroizing<String>>>,
}

impl Request {
    pub(crate) async fn run(self, connection: &Mutex<Connection>, social: &Social) {
        let result = timeout(AUTH_WAIT, self.authorize(connection, social))
            .await
            .unwrap_or(Err(Error::Unavailable));
        let _ = self.reply.send(result);
    }

    async fn authorize(
        &self,
        connection: &Mutex<Connection>,
        social: &Social,
    ) -> Result<Zeroizing<String>> {
        let (session, response) = {
            let conn = connection.lock().await;
            let state = conn.state_snapshot().await;
            if self.reply.is_closed()
                || self.lifetime.strong_count() == 0
                || !social.wardrobe_owner(self.owner)
                || state.steamid != Some(self.owner)
                || state.close_reason.is_some()
            {
                return Err(Error::Stale);
            }
            let session = state.client_session_id.ok_or(Error::Stale)?;
            let login = self.login.upgrade().ok_or(Error::Stale)?;
            if !token_matches(&login, self.owner) {
                return Err(Error::Stale);
            }
            let mut request = AccessRequest {
                refresh_token: Some(login.to_string()),
                steamid: Some(self.owner),
                renewal_type: Some(0), // Never rotate the user's saved refresh token.
            };
            let header = CMsgProtoBufHeader {
                steamid: Some(self.owner),
                client_sessionid: Some(session),
                target_job_name: Some("Authentication.GenerateAccessTokenForApp#1".into()),
                ..Default::default()
            };
            let reply = conn
                .send_request(EMsg::ServiceMethodCallFromClient, header, &request)
                .await;
            request.refresh_token.zeroize();
            (session, reply.map_err(|_| Error::Unavailable)?)
        };
        let packet = response
            .await
            .ok()
            .and_then(std::result::Result::ok)
            .ok_or(Error::Unavailable)?;
        let login = self.login.upgrade().ok_or(Error::Stale)?;
        if !social.wardrobe_owner(self.owner) || self.lifetime.strong_count() == 0 {
            return Err(Error::Stale);
        }
        let access = decode(packet, self.owner, session)?;
        // A refresh token is only ever sent to the authenticated CM.
        if access.as_str() == login.as_str() {
            return Err(Error::Rejected);
        }
        Ok(access)
    }
}

// The authenticated CM reply is authoritative. Check its subject again so
// a mixed-up login or a malformed cookie value cannot cross account boundaries.
fn token_matches(token: &str, owner: u64) -> bool {
    token.len() <= MAX_TOKEN
        && token.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        })
        && steamid_from_refresh_token(token) == Some(owner)
}

fn decode(packet: Packet, owner: u64, session: i32) -> Result<Zeroizing<String>> {
    if packet.emsg != EMsg::ServiceMethodResponse.raw()
        || packet.body.len() > MAX_TOKEN * 2
        || packet.header.steamid.is_some_and(|id| id != owner)
        || packet
            .header
            .client_sessionid
            .is_some_and(|id| id != session)
    {
        return Err(Error::Stale);
    }
    if packet.header.eresult != Some(1) {
        return Err(Error::Rejected);
    }
    let mut reply = packet
        .decode_body::<AccessResponse>()
        .map_err(|_| Error::Unavailable)?;
    reply.refresh_token.zeroize();
    let access = Zeroizing::new(reply.access_token.ok_or(Error::Unavailable)?);
    token_matches(&access, owner)
        .then_some(access)
        .ok_or(Error::Stale)
}

/// One operation, including its preflight and readback. No Debug implementation:
/// requests may contain private profile information and authentication material.
pub struct Editor {
    owner: u64,
    social: Social,
    login: Weak<String>,
    lifetime: Weak<()>,
    client: Client,
    csrf: String,
    cookie: Zeroizing<String>,
}

impl Social {
    pub async fn profile_editor(
        &self,
        owner: u64,
        login: Weak<String>,
        lifetime: Weak<()>,
    ) -> Result<Editor> {
        if !self.wardrobe_owner(owner) || login.strong_count() == 0 || lifetime.strong_count() == 0
        {
            return Err(Error::Stale);
        }
        let (reply, result) = oneshot::channel();
        if !self.queue_community(Request {
            owner,
            login: login.clone(),
            lifetime: lifetime.clone(),
            reply,
        }) {
            return Err(Error::Unavailable);
        }
        let token = timeout(AUTH_WAIT, result)
            .await
            .ok()
            .and_then(|r| r.ok())
            .ok_or(Error::Unavailable)??;
        let mut bytes = [0; 12];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| Error::Unavailable)?;
        let csrf: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let cookie = Zeroizing::new(format!(
            "steamLoginSecure={owner}%7C%7C{}; sessionid={csrf}",
            token.as_str()
        ));
        let client = Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(18))
            .user_agent("DASH")
            .build()
            .map_err(|_| Error::Unavailable)?;
        Ok(Editor {
            owner,
            social: self.clone(),
            login,
            lifetime,
            client,
            csrf,
            cookie,
        })
    }
}

impl Editor {
    fn active(&self) -> bool {
        self.lifetime.strong_count() > 0
            && self.login.strong_count() > 0
            && self.social.wardrobe_owner(self.owner)
    }

    async fn send(&self, request: RequestBuilder, write: bool) -> Result<String> {
        if !self.active() {
            return Err(Error::Stale);
        }
        let mut cookie = HeaderValue::from_str(&self.cookie).map_err(|_| Error::Unavailable)?;
        cookie.set_sensitive(true);
        let (limit, failure) = if write {
            (MAX_RECEIPT, Error::Unconfirmed)
        } else {
            (MAX_PAGE, Error::Unavailable)
        };
        let mut response = request
            .header(COOKIE, cookie)
            .send()
            .await
            .map_err(|_| failure)?;
        if response.status().is_client_error() {
            return Err(Error::Rejected);
        }
        if response.status() != 200 || response.content_length().is_some_and(|n| n > limit as u64) {
            return Err(failure);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| failure)? {
            if chunk.len() > limit - bytes.len() {
                return Err(failure);
            }
            bytes.extend_from_slice(&chunk);
        }
        if !self.active() {
            return Err(if write {
                Error::Unconfirmed
            } else {
                Error::Stale
            });
        }
        String::from_utf8(bytes).map_err(|_| failure)
    }

    pub async fn page(&self, page: Page) -> Result<String> {
        let section = match page {
            Page::Info => "info",
            Page::Settings => "settings",
            Page::Showcase => "showcases",
        };
        let url = format!("{HOST}/profiles/{}/edit/{section}?l=russian", self.owner);
        self.send(
            self.client.get(url).header(CACHE_CONTROL, "no-cache"),
            false,
        )
        .await
    }

    pub async fn groups(&self) -> Result<String> {
        let url = format!(
            "{HOST}/profiles/{}/ajaxgroupinvite?select_primary=1&json=1&l=russian",
            self.owner
        );
        self.send(self.client.get(url), false).await
    }

    pub async fn locations(&self, country: &str, state: &str) -> Result<String> {
        if country.is_empty() && !state.is_empty()
            || [country, state]
                .iter()
                .any(|s| s.len() > 12 || !s.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            return Err(Error::Invalid);
        }
        let mut url = format!("{HOST}/actions/QueryLocations/");
        if !country.is_empty() {
            url.push_str(country);
            url.push('/');
            url.push_str(state);
        }
        url.push_str("?l=russian");
        self.send(self.client.get(url), false).await
    }

    async fn post(&self, url: String, form: Form) -> Result<String> {
        let request = self
            .client
            .post(url)
            .header(ORIGIN, HOST)
            .header(REFERER, format!("{HOST}/profiles/{}/edit/", self.owner))
            .multipart(form);
        self.send(request, true).await
    }

    pub async fn submit(
        &self,
        endpoint: Endpoint,
        fields: Vec<(String, String)>,
    ) -> Result<String> {
        validate_fields(endpoint, &fields)?;
        // SetShowcaseGame submits only the selected app to the authenticated
        // owner's fixed route. Never accept extra controls or a caller URL.
        if let Some(mut params) = endpoint.collector_fields() {
            params.push(("sessionid", self.csrf.clone()));
            let url = format!("{HOST}/profiles/{}/ajaxsetshowcaseconfig", self.owner);
            let request = self
                .client
                .post(url)
                .header(ORIGIN, HOST)
                .header(REFERER, format!("{HOST}/profiles/{}/edit/", self.owner))
                .form(&params);
            return self.send(request, true).await;
        }
        let mut form = Form::new();
        for (name, value) in fields {
            form = form.text(name, value);
        }
        let route = if endpoint == Endpoint::Privacy {
            form = form.text("sessionid", self.csrf.clone());
            "ajaxsetprivacy"
        } else {
            let kind = match endpoint {
                Endpoint::General => "profileSave",
                Endpoint::Showcase => "showcases",
                Endpoint::Group => "favoriteclan",
                Endpoint::Privacy
                | Endpoint::Collector { .. }
                | Endpoint::ClearCollector { .. } => unreachable!(),
            };
            form = form
                .text("sessionID", self.csrf.clone())
                .text("type", kind)
                .text("json", "1");
            "edit"
        };
        self.post(format!("{HOST}/profiles/{}/{route}/", self.owner), form)
            .await
    }

    pub async fn upload(&self, jpeg: &[u8]) -> Result<String> {
        if jpeg.len() > 1024 * 1024
            || !jpeg.starts_with(&[0xff, 0xd8, 0xff])
            || !jpeg.ends_with(&[0xff, 0xd9])
        {
            return Err(Error::Invalid);
        }
        let avatar = Part::bytes(jpeg.to_vec())
            .file_name("avatar.jpg")
            .mime_str("image/jpeg")
            .map_err(|_| Error::Invalid)?;
        let form = Form::new()
            .text("sessionid", self.csrf.clone())
            .text("sId", self.owner.to_string())
            .text("type", "player_avatar_image")
            .text("doSub", "1")
            .text("json", "1")
            .part("avatar", avatar);
        self.post(format!("{HOST}/actions/FileUploader/"), form)
            .await
    }
}

fn validate_fields(endpoint: Endpoint, fields: &[(String, String)]) -> Result<()> {
    let allowed: &[&str] = match endpoint {
        Endpoint::Privacy => &["Privacy", "eCommentPermission"],
        Endpoint::Group => &["primary_group_steamid"],
        Endpoint::General => &[
            "personaName",
            "real_name",
            "summary",
            "customURL",
            "country",
            "state",
            "city",
            "hide_profile_awards",
        ],
        Endpoint::Showcase => &[],
        Endpoint::Collector { app: 0, .. } => return Err(Error::Invalid),
        Endpoint::Collector { slot, .. } | Endpoint::ClearCollector { slot, .. } => {
            return (fields.is_empty() && slot < 12)
                .then_some(())
                .ok_or(Error::Invalid);
        }
    };
    if fields.is_empty()
        || fields.len() > 4096
        || fields.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>() > 1024 * 1024
    {
        return Err(Error::Invalid);
    }
    if endpoint == Endpoint::Showcase {
        if fields.iter().any(|(key, _)| {
            !["rgShowcase", "profile_showcase", "showcase_"]
                .iter()
                .any(|prefix| key.starts_with(prefix))
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'[' | b']'))
        }) {
            return Err(Error::Invalid);
        }
    } else if allowed.len() != fields.len()
        || allowed
            .iter()
            .any(|&name| !fields.iter().any(|(k, _)| k == name))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn game_collector_only_accepts_a_typed_game_and_a_supported_slot() {
        use super::{Endpoint, Error, validate_fields};
        let endpoint = |slot, app| Endpoint::Collector {
            purchase: 94,
            slot,
            app,
        };
        assert_eq!(validate_fields(endpoint(11, 42), &[]), Ok(()));
        assert_eq!(validate_fields(endpoint(12, 42), &[]), Err(Error::Invalid));
        assert_eq!(validate_fields(endpoint(0, 0), &[]), Err(Error::Invalid));
        assert_eq!(
            validate_fields(endpoint(0, 42), &[("slot".into(), "5".into())]),
            Err(Error::Invalid)
        );
    }
    #[test]
    fn clearing_a_collector_omits_the_app_and_does_not_accept_other_controls() {
        let clear = |slot| Endpoint::ClearCollector { purchase: 94, slot };
        assert_eq!(validate_fields(clear(2), &[]), Ok(()));
        assert_eq!(validate_fields(clear(12), &[]), Err(Error::Invalid));
        assert_eq!(
            validate_fields(clear(2), &[("appid".into(), "11".into())]),
            Err(Error::Invalid)
        );
        let mut fields = clear(2).collector_fields().unwrap();
        assert_eq!(
            fields,
            [
                ("customization_type", "2".into()),
                ("purchaseid", "94".into()),
                ("slot", "2".into())
            ]
        );
        fields.push(("appid", "42".into()));
        let update = Endpoint::Collector {
            purchase: 94,
            slot: 2,
            app: 42,
        };
        assert_eq!(update.collector_fields().unwrap(), fields);
    }
    use super::*;
    use prost::Message;
    use std::sync::Arc;

    const OWNER: u64 = 76561198000000000;
    // A synthetic sub claim. No signature, no live session, no network.
    const FIXTURE: &str = "test.eyJzdWIiOiI3NjU2MTE5ODAwMDAwMDAwMCIsImF1ZCI6WyJ3ZWIiXX0.test";

    fn response() -> Packet {
        Packet {
            emsg: EMsg::ServiceMethodResponse.raw(),
            header: CMsgProtoBufHeader {
                steamid: Some(OWNER),
                client_sessionid: Some(4),
                eresult: Some(1),
                ..Default::default()
            },
            body: AccessResponse {
                access_token: Some(FIXTURE.to_owned()),
                refresh_token: None,
            }
            .encode_to_vec()
            .into(),
        }
    }

    #[test]
    fn exchange_requires_the_same_authenticated_subject_and_cm_session() {
        assert!(decode(response(), OWNER, 4).is_ok());
        assert!(matches!(decode(response(), OWNER, 7), Err(Error::Stale)));
        let mut wrong = response();
        wrong.header.steamid = Some(OWNER + 1);
        assert!(matches!(decode(wrong, OWNER + 1, 4), Err(Error::Stale)));
        let mut denied = response();
        denied.header.eresult = Some(15);
        assert!(matches!(decode(denied, OWNER, 4), Err(Error::Rejected)));
        let mut huge = response();
        huge.body = vec![0; MAX_TOKEN * 2 + 1].into();
        assert!(decode(huge, OWNER, 4).is_err());
        for suffix in ["; sessionid=other", "\r\n", ".extra"] {
            assert!(!token_matches(&format!("{FIXTURE}{suffix}"), OWNER));
        }
    }

    #[tokio::test]
    async fn leaving_editor_revokes_pending_requests_without_retaining_login() {
        let service = crate::social::Service::default();
        service.set_owner(Some(OWNER));
        let login = Arc::new(FIXTURE.to_owned());
        let editor = Arc::new(());
        let lifetime = Arc::downgrade(&editor);
        drop(editor);
        let result = service
            .handle
            .profile_editor(OWNER, Arc::downgrade(&login), lifetime)
            .await;
        assert!(matches!(result, Err(Error::Stale)));
        assert_eq!(Arc::strong_count(&login), 1);
        assert!(service.requests.is_empty());
    }

    #[test]
    fn endpoints_do_not_accept_cross_form_or_session_fields() {
        let fields = [
            ("Privacy".into(), "{}".into()),
            ("eCommentPermission".into(), "0".into()),
        ];
        assert_eq!(validate_fields(Endpoint::Privacy, &fields), Ok(()));
        assert_eq!(
            validate_fields(Endpoint::General, &fields),
            Err(Error::Invalid)
        );
        let mut slots = vec![
            ("profile_showcase[]".into(), "17".into()),
            ("profile_showcase_purchaseid[]".into(), "0".into()),
            ("rgShowcaseConfig[17][0][appid]".into(), "42".into()),
        ];
        assert_eq!(validate_fields(Endpoint::Showcase, &slots), Ok(()));
        slots.push(("sessionID".into(), "override".into()));
        assert_eq!(
            validate_fields(Endpoint::Showcase, &slots),
            Err(Error::Invalid)
        );
        assert!(
            validate_fields(Endpoint::Group, &[("sessionID".into(), "override".into())]).is_err()
        );
    }
}
