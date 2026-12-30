//! One explicitly confirmed free-on-demand request on the current Steam CM login.
//! SteamKit SteamApps.RequestFreeLicense uses the client message and source job ID.
//! https://github.com/SteamTracking/Protobufs/blob/master/steam/steammessages_clientserver_2.proto#L202-L210
use super::{
    CMsgProtoBufHeader, Connection, Duration, EMsg, Mutex, SteamClient, is_person, timeout,
};
use prost::Message;
use std::{
    sync::{Arc, Weak},
    time::Instant,
};
use steam_cm_protocol::{connection::ConnectionState, message::Packet};

const WAIT: Duration = Duration::from_secs(12);
const CONNECTION_WAIT: Duration = Duration::from_secs(2);
const RATE_PAUSE: Duration = Duration::from_secs(60);
const MAX_REPLY: usize = 2048;
const MAX_GRANTS: usize = 128;

#[derive(Clone)]
pub struct FreeLicense {
    owner: u64,
    connection: Weak<Mutex<Connection>>,
    // The launcher retains one handle per login. Its clones share the
    // in-flight guard and a short local pause after Steam rate-limits it.
    pause: Arc<Mutex<Option<Instant>>>,
}

impl SteamClient {
    pub fn free_license(&self, owner: u64) -> Option<FreeLicense> {
        if !is_person(owner) {
            return None;
        }
        Some(FreeLicense {
            owner,
            connection: Arc::downgrade(self.connection.as_ref()?),
            pause: Arc::default(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Grant {
    /// Steam explicitly included the selected app. Installation still requires
    /// a confirmed license in the account's normal library refresh.
    App,
    /// A package was granted without an app ID. Verify in the library.
    PackageOnly,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failure {
    Disconnected,
    Busy,
    RateLimited,
    Rejected(i32),
    NoGrant,
    /// The request may have been processed. Do not retry automatically.
    Unconfirmed,
}

type Result<T> = std::result::Result<T, Failure>;

// Field 2 is repeated uint32 in proto2. A single required, unpacked value
// produces exactly one entry and makes it impossible to submit a batch.
#[derive(Message)]
struct Request {
    #[prost(uint32, required, tag = "2")]
    appid: u32,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Reply {
    #[prost(uint32, optional, tag = "1")]
    eresult: Option<u32>,
    #[prost(uint32, repeated, packed = "false", tag = "2")]
    packages: Vec<u32>,
    #[prost(uint32, repeated, packed = "false", tag = "3")]
    apps: Vec<u32>,
}

fn result_code(code: i32) -> Result<()> {
    // Steamworks EResult. LimitExceeded (25) can be permanent, so preserve it
    // as a rejection distinct from RateLimitExceeded (84).
    match code {
        1 => Ok(()),
        10 => Err(Failure::Busy),
        84 | 96 => Err(Failure::RateLimited),
        16 | 22 | ..=0 => Err(Failure::Unconfirmed),
        _ => Err(Failure::Rejected(code)),
    }
}

fn session(owner: u64, state: &ConnectionState) -> Result<i32> {
    if !is_person(owner) || state.steamid != Some(owner) || state.close_reason.is_some() {
        return Err(Failure::Disconnected);
    }
    state.client_session_id.ok_or(Failure::Disconnected)
}

fn decode(owner: u64, login: i32, appid: u32, packet: Packet) -> Result<Grant> {
    if packet.emsg != EMsg::ClientRequestFreeLicenseResponse.raw()
        || packet.jobid_target().is_none()
        || packet.header.steamid.is_some_and(|id| id != owner)
        || packet.header.client_sessionid.is_some_and(|id| id != login)
        || packet.body.len() > MAX_REPLY
    {
        return Err(Failure::Unconfirmed);
    }
    // A client message carries its authoritative EResult in the body. An
    // explicit header failure must also prevent a success result.
    if let Some(code) = packet.header.eresult {
        result_code(code)?;
    }
    let reply = packet
        .decode_body::<Reply>()
        .map_err(|_| Failure::Unconfirmed)?;
    let code = reply
        .eresult
        .and_then(|n| i32::try_from(n).ok())
        .ok_or(Failure::Unconfirmed)?;
    result_code(code)?;
    if reply.apps.len() + reply.packages.len() > MAX_GRANTS
        || reply
            .apps
            .iter()
            .chain(&reply.packages)
            .any(|&id| matches!(id, 0 | u32::MAX))
    {
        return Err(Failure::Unconfirmed);
    }
    if reply.apps.contains(&appid) {
        Ok(Grant::App)
    } else if !reply.apps.is_empty() {
        Err(Failure::Unconfirmed)
    } else if !reply.packages.is_empty() {
        Ok(Grant::PackageOnly)
    } else {
        Err(Failure::NoGrant)
    }
}

// Wait only for unrelated CM traffic, inside the existing end-to-end deadline.
// The waiter must not keep an otherwise detached connection alive for a write.
async fn connection_slot<T>(
    shared: &Weak<Mutex<T>>,
    wait: Duration,
) -> Result<tokio::sync::OwnedMutexGuard<T>> {
    let connection = shared.upgrade().ok_or(Failure::Disconnected)?;
    let guard = timeout(wait, connection.lock_owned()).await.map_err(|_| Failure::Busy)?;
    if shared.strong_count() == 1 {
        return Err(Failure::Disconnected);
    }
    Ok(guard)
}

impl FreeLicense {
    pub fn same_session(&self, other: &Self) -> bool {
        self.owner == other.owner && self.connection.ptr_eq(&other.connection)
    }

    /// Invoke only after the user confirms this exact account and app ID.
    /// Never queue a second grant or replay a lost response.
    pub async fn request_confirmed(&self, owner: u64, appid: u32) -> Result<Grant> {
        if owner != self.owner || !is_person(owner) {
            return Err(Failure::Disconnected);
        }
        if matches!(appid, 0 | u32::MAX) {
            return Err(Failure::Unconfirmed);
        }
        self.once(WAIT, self.submit(appid)).await
    }

    async fn once(
        &self,
        wait: Duration,
        request: impl Future<Output = Result<Grant>>,
    ) -> Result<Grant> {
        let mut pause = self.pause.try_lock().map_err(|_| Failure::Busy)?;
        if pause.is_some_and(|until| Instant::now() < until) {
            return Err(Failure::RateLimited);
        }
        let result = timeout(wait, request)
            .await
            .unwrap_or(Err(Failure::Unconfirmed));
        if result == Err(Failure::RateLimited) {
            *pause = Some(Instant::now() + RATE_PAUSE);
        }
        result
    }

    async fn submit(&self, appid: u32) -> Result<Grant> {
        let (login, rx) = {
            let conn = connection_slot(&self.connection, CONNECTION_WAIT).await?;
            let login = session(self.owner, &conn.state_snapshot().await)?;
            let header = CMsgProtoBufHeader {
                steamid: Some(self.owner),
                client_sessionid: Some(login),
                ..Default::default()
            };
            // send_request assigns a fresh source job ID and only routes the
            // response with that target job ID to this receiver.
            let rx = conn
                .send_request(EMsg::ClientRequestFreeLicense, header, &Request { appid })
                .await
                .map_err(|_| Failure::Unconfirmed)?;
            (login, rx)
        };
        // After sending, even a disconnect leaves the actual result unknown.
        let packet = rx
            .await
            .map_err(|_| Failure::Unconfirmed)?
            .map_err(|_| Failure::Unconfirmed)?;
        let connection = self.connection.upgrade().ok_or(Failure::Unconfirmed)?;
        if session(self.owner, &connection.lock().await.state_snapshot().await) != Ok(login) {
            return Err(Failure::Unconfirmed);
        }
        decode(self.owner, login, appid, packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u64 = 0x0110_0001_0000_0012;
    const LOGIN: i32 = 55;
    const APP: u32 = 440;

    fn packet(body: Vec<u8>) -> Packet {
        Packet {
            emsg: EMsg::ClientRequestFreeLicenseResponse.raw(),
            header: CMsgProtoBufHeader {
                steamid: Some(OWNER),
                client_sessionid: Some(LOGIN),
                jobid_target: Some(9),
                ..Default::default()
            },
            body: body.into(),
        }
    }

    fn result(body: &[u8]) -> Result<Grant> {
        decode(OWNER, LOGIN, APP, packet(body.to_vec()))
    }

    #[test]
    fn wire_sends_only_one_app_in_field_two() {
        assert_eq!(EMsg::ClientRequestFreeLicense.raw(), 5572);
        assert_eq!(EMsg::ClientRequestFreeLicenseResponse.raw(), 5573);
        assert_eq!(Request { appid: APP }.encode_to_vec(), [16, 184, 3]);
    }

    #[test]
    fn distinguishes_app_from_package_and_wrong_app() {
        assert_eq!(result(&[8, 1, 16, 5, 24, 184, 3]), Ok(Grant::App));
        assert_eq!(result(&[8, 1, 24, 42, 24, 184, 3]), Ok(Grant::App));
        assert_eq!(result(&[8, 1, 16, 184, 3]), Ok(Grant::PackageOnly));
        assert_eq!(result(&[8, 1, 16, 5, 24, 42]), Err(Failure::Unconfirmed));
        assert_eq!(result(&[8, 1]), Err(Failure::NoGrant));
    }

    #[test]
    fn requires_positive_body_result_and_no_header_error() {
        for (code, failure) in [
            (10, Failure::Busy),
            (15, Failure::Rejected(15)),
            (16, Failure::Unconfirmed),
            (22, Failure::Unconfirmed),
            (25, Failure::Rejected(25)),
            (84, Failure::RateLimited),
            (96, Failure::RateLimited),
        ] {
            let mut response = packet(vec![8, code, 24, 184, 3]);
            response.header.eresult = Some(1);
            assert_eq!(decode(OWNER, LOGIN, APP, response), Err(failure));
        }
        let mut response = packet(vec![8, 1, 24, 184, 3]);
        response.header.eresult = Some(15);
        assert_eq!(
            decode(OWNER, LOGIN, APP, response),
            Err(Failure::Rejected(15))
        );
        assert_eq!(result(&[24, 184, 3]), Err(Failure::Unconfirmed));
        assert_eq!(result(&[8, 1, 24, 128]), Err(Failure::Unconfirmed));
    }

    #[test]
    fn rejects_wrong_job_kind_account_or_login() {
        let success = || packet(vec![8, 1, 24, 184, 3]);
        let mut response = success();
        response.emsg = EMsg::ClientRequestFreeLicense.raw();
        assert_eq!(
            decode(OWNER, LOGIN, APP, response),
            Err(Failure::Unconfirmed)
        );
        let mut response = success();
        response.header.jobid_target = None;
        assert_eq!(
            decode(OWNER, LOGIN, APP, response),
            Err(Failure::Unconfirmed)
        );
        assert_eq!(
            decode(OWNER + 1, LOGIN, APP, success()),
            Err(Failure::Unconfirmed)
        );
        assert_eq!(
            decode(OWNER, LOGIN + 1, APP, success()),
            Err(Failure::Unconfirmed)
        );
    }

    #[test]
    fn caps_combined_package_and_app_count_and_validates_ids() {
        let mut reply = Reply {
            eresult: Some(1),
            packages: vec![1; MAX_GRANTS - 1],
            apps: vec![APP],
        };
        assert_eq!(result(&reply.encode_to_vec()), Ok(Grant::App));
        reply.packages.push(2);
        assert_eq!(result(&reply.encode_to_vec()), Err(Failure::Unconfirmed));
        for invalid in [0, u32::MAX] {
            reply.packages = vec![invalid];
            assert_eq!(result(&reply.encode_to_vec()), Err(Failure::Unconfirmed));
        }
        assert_eq!(result(&vec![0; MAX_REPLY + 1]), Err(Failure::Unconfirmed));
    }

    #[test]
    fn requires_open_connection_with_current_login() {
        let mut state = ConnectionState {
            steamid: Some(OWNER),
            client_session_id: Some(LOGIN),
            ..Default::default()
        };
        assert_eq!(session(OWNER, &state), Ok(LOGIN));
        assert_eq!(session(OWNER + 1, &state), Err(Failure::Disconnected));
        state.client_session_id = None;
        assert_eq!(session(OWNER, &state), Err(Failure::Disconnected));
        state.client_session_id = Some(LOGIN);
        state.close_reason = Some("closed".into());
        assert_eq!(session(OWNER, &state), Err(Failure::Disconnected));
    }

    #[tokio::test]
    async fn unrelated_cm_work_can_finish_without_queuing_a_second_grant() {
        let api = FreeLicense {
            owner: OWNER,
            connection: Weak::new(),
            pause: Arc::default(),
        };
        let connection = Arc::new(Mutex::new(()));
        let shared = Arc::downgrade(&connection);
        let held = connection.lock().await;
        let mut sends = 0;
        let (first, duplicate) = tokio::join!(
            biased;
            api.once(WAIT, async {
                let _guard = connection_slot(&shared, CONNECTION_WAIT).await?;
                sends += 1;
                Ok(Grant::App)
            }),
            async {
                let duplicate = api.clone().request_confirmed(OWNER, APP).await;
                drop(held);
                duplicate
            }
        );
        assert_eq!(first, Ok(Grant::App));
        assert_eq!(duplicate, Err(Failure::Busy));
        assert_eq!(sends, 1);
        let held = connection.lock().await;
        assert!(matches!(
            connection_slot(&shared, Duration::from_millis(1)).await,
            Err(Failure::Busy)
        ));
        drop(held);
        assert!(connection.try_lock().is_ok());
        let held = connection.lock_owned().await;
        let (result, ()) = tokio::join!(
            biased;
            connection_slot(&shared, CONNECTION_WAIT),
            async { drop(held) }
        );
        assert!(matches!(result, Err(Failure::Disconnected)));
    }

    #[tokio::test]
    async fn handles_share_busy_and_rate_limits_and_never_replay_timeouts() {
        let api = FreeLicense {
            owner: OWNER,
            connection: Weak::new(),
            pause: Arc::default(),
        };
        let other = api.clone();
        assert!(api.same_session(&other));
        assert_eq!(
            other.request_confirmed(OWNER, 0).await,
            Err(Failure::Unconfirmed)
        );
        let guard = api.pause.try_lock().unwrap();
        assert_eq!(
            other.request_confirmed(OWNER + 1, APP).await,
            Err(Failure::Disconnected)
        );
        assert_eq!(
            other.request_confirmed(OWNER, APP).await,
            Err(Failure::Busy)
        );
        drop(guard);
        let mut runs = 0;
        let lost = api
            .once(Duration::from_millis(1), async {
                runs += 1;
                std::future::pending().await
            })
            .await;
        assert_eq!(lost, Err(Failure::Unconfirmed));
        assert_eq!(runs, 1);
        let limited = api.once(WAIT, async { Err(Failure::RateLimited) }).await;
        assert_eq!(limited, Err(Failure::RateLimited));
        assert_eq!(
            other.request_confirmed(OWNER, APP).await,
            Err(Failure::RateLimited)
        );
        *api.pause.try_lock().unwrap() = Some(Instant::now());
        assert_eq!(
            other.request_confirmed(OWNER, APP).await,
            Err(Failure::Disconnected)
        );
    }
}
