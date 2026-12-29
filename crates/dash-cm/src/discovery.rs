//! Personal Steam selections via StoreQuery. The published Store.GetDiscoveryQueue
//! request has no skip_mark_seen field. This operation never touches the queue.
//! https://github.com/SteamTracking/Protobufs/blob/master/webui/service_storequery.proto
use super::{
    CMsgProtoBufHeader, Connection, Duration, EMsg, Mutex, SteamClient, is_person, timeout,
};
use prost::Message;
use std::sync::{Arc, Weak};
use steam_cm_protocol::{connection::ConnectionState, message::Packet};

// bConstMethod=true, ePrivilege=1. The authenticated session supplies the user
// and Steam supplies both the personal tag priorities and item ordering.
const METHOD: &str = "StoreQuery.GetItemByUserCombinedTagsPriority#1";
const LIMIT: usize = 32;
const MAX_REPLY: usize = 64 * 1024;

#[derive(Clone)]
pub struct Discovery {
    connection: Weak<Mutex<Connection>>,
    owner: u64,
}

impl SteamClient {
    pub fn discovery(&self, owner: u64) -> Option<Discovery> {
        if !is_person(owner) {
            return None;
        }
        Some(Discovery {
            connection: Arc::downgrade(self.connection.as_ref()?),
            owner,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failure {
    Disconnected,
    Unconfirmed,
    Rejected(i32),
}

#[derive(Message)]
struct Query {
    #[prost(uint32, required, tag = "2")]
    max_items: u32,
    #[prost(bool, required, tag = "3")]
    randomize: bool,
    #[prost(bool, required, tag = "4")]
    include_packages: bool,
    #[prost(bool, required, tag = "5")]
    include_bundles: bool,
}

const QUERY: Query = Query {
    max_items: LIMIT as u32,
    randomize: false,
    include_packages: false,
    include_bundles: false,
};

// Tag IDs and names are not needed by DASH. Only decode StoreItemID rows.
#[derive(Message)]
#[prost(skip_debug)]
struct Selection {
    #[prost(message, repeated, tag = "2")]
    items: Vec<Item>,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Item {
    #[prost(uint32, tag = "1")]
    appid: u32,
    #[prost(uint32, tag = "2")]
    package: u32,
    #[prost(uint32, tag = "3")]
    bundle: u32,
    #[prost(uint32, tag = "4")]
    tag: u32,
    #[prost(uint32, tag = "5")]
    creator: u32,
    #[prost(uint32, tag = "6")]
    hub: u32,
    #[prost(fixed64, tag = "7")]
    sale_page: u64,
}

impl Selection {
    fn appids(self) -> Result<Vec<u32>, Failure> {
        let mut result = Vec::with_capacity(self.items.len().min(LIMIT));
        for item in self.items {
            if matches!(item.appid, 0 | u32::MAX)
                || item.package != 0
                || item.bundle != 0
                || item.tag != 0
                || item.creator != 0
                || item.hub != 0
                || item.sale_page != 0
                || result.contains(&item.appid)
            {
                continue;
            }
            result.push(item.appid);
            if result.len() == LIMIT {
                break;
            }
        }
        if result.is_empty() {
            return Err(Failure::Unconfirmed);
        }
        Ok(result)
    }
}

impl Discovery {
    pub(super) fn account_id(&self) -> u64 {
        self.owner
    }

    pub fn same_session(&self, other: &Self) -> bool {
        self.owner == other.owner && self.connection.ptr_eq(&other.connection)
    }

    fn session(&self, state: &ConnectionState) -> Result<i32, Failure> {
        if state.steamid != Some(self.owner) || state.close_reason.is_some() {
            return Err(Failure::Disconnected);
        }
        state.client_session_id.ok_or(Failure::Disconnected)
    }

    fn response<T: Message + Default>(
        &self,
        session: i32,
        method: &str,
        packet: Packet,
    ) -> Result<T, Failure> {
        if packet.header.steamid.is_some_and(|id| id != self.owner)
            || packet
                .header
                .client_sessionid
                .is_some_and(|id| id != session)
        {
            return Err(Failure::Disconnected);
        }
        if packet.emsg != EMsg::ServiceMethodResponse.raw()
            || packet.target_job_name().is_some_and(|name| name != method)
            || match method {
                crate::profile_games::METHOD => !crate::profile_games::bounded(&packet.body),
                _ => packet.body.len() > MAX_REPLY,
            }
        {
            return Err(Failure::Unconfirmed);
        }
        match packet.header.eresult {
            Some(1) => packet.decode_body::<T>().map_err(|_| Failure::Unconfirmed),
            Some(code) => Err(Failure::Rejected(code)),
            None => Err(Failure::Unconfirmed),
        }
    }

    /// Fetch at most 32 distinct app IDs. The caller must compare the handle
    /// and slot generation with the selected account again before publishing.
    pub async fn list(&self, owner: u64) -> Result<Vec<u32>, Failure> {
        self.read::<Selection>(owner, METHOD, &QUERY)
            .await?
            .appids()
    }

    // Both personal recommendations and per-app friend interest are read
    // through the selected login and share the same response validation.
    pub(super) async fn read<T: Message + Default>(
        &self,
        owner: u64,
        method: &'static str,
        request: &impl Message,
    ) -> Result<T, Failure> {
        if self.owner != owner || !is_person(owner) {
            return Err(Failure::Disconnected);
        }
        timeout(Duration::from_secs(12), async {
            let (session, rx) = {
                let connection = self.connection.upgrade().ok_or(Failure::Disconnected)?;
                let conn = connection.lock().await;
                let session = self.session(&conn.state_snapshot().await)?;
                let header = CMsgProtoBufHeader {
                    steamid: Some(owner),
                    client_sessionid: Some(session),
                    target_job_name: Some(method.into()),
                    ..Default::default()
                };
                let rx = conn
                    .send_request(EMsg::ServiceMethodCallFromClient, header, request)
                    .await
                    .map_err(|_| Failure::Disconnected)?;
                (session, rx)
            };
            // CM routes this receiver by job ID. Release both the lock and
            // the strong connection reference while waiting for the reply.
            let packet = rx
                .await
                .map_err(|_| Failure::Disconnected)?
                .map_err(|_| Failure::Unconfirmed)?;
            let connection = self.connection.upgrade().ok_or(Failure::Disconnected)?;
            if self.session(&connection.lock().await.state_snapshot().await)? != session {
                return Err(Failure::Disconnected);
            }
            self.response(session, method, packet)
        })
        .await
        .map_err(|_| Failure::Unconfirmed)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u64 = 0x0110_0001_0000_0012;
    const SESSION: i32 = 55;

    impl Discovery {
        fn decode(&self, session: i32, packet: Packet) -> Result<Vec<u32>, Failure> {
            self.response::<Selection>(session, METHOD, packet)?
                .appids()
        }
    }

    fn handle() -> Discovery {
        Discovery {
            owner: OWNER,
            connection: Weak::new(),
        }
    }

    fn packet(body: Vec<u8>) -> Packet {
        Packet {
            emsg: EMsg::ServiceMethodResponse.raw(),
            header: CMsgProtoBufHeader {
                eresult: Some(1),
                steamid: Some(OWNER),
                client_sessionid: Some(SESSION),
                target_job_name: Some(METHOD.into()),
                ..Default::default()
            },
            body: body.into(),
        }
    }

    #[test]
    fn discovery_query_is_only_the_bounded_personal_store_read() {
        assert_eq!(METHOD, "StoreQuery.GetItemByUserCombinedTagsPriority#1");
        assert_eq!(QUERY.encode_to_vec(), [16, 32, 24, 0, 32, 0, 40, 0]);
    }

    #[test]
    fn profile_games_large_reply_is_bound_to_the_viewers_job() {
        let api = handle();
        let mut reply = packet([18, 3, 8, 184, 3].repeat(MAX_REPLY / 5 + 1));
        assert!(
            api.response::<Selection>(SESSION, METHOD, reply.clone())
                .is_err()
        );
        let method = crate::profile_games::METHOD;
        reply.header.target_job_name = Some(method.into());
        assert!(
            api.response::<Selection>(SESSION, method, reply.clone())
                .is_ok()
        );
        reply.header.steamid = Some(OWNER + 1);
        assert!(matches!(
            api.response::<Selection>(SESSION, method, reply),
            Err(Failure::Disconnected)
        ));
    }

    #[test]
    fn discovery_decodes_appids_in_steam_order_without_using_tag_ids_or_names() {
        let body = vec![
            8, 77, // tag ID
            18, 3, 8, 184, 3, // app 440
            18, 2, 16, 32, // package 32
            18, 2, 24, 33, // bundle 33
            18, 2, 8, 9, // app 9
            18, 3, 8, 184, 3, // duplicate
            26, 3, b'r', b'p', b'g', // tag name
        ];
        assert_eq!(handle().decode(SESSION, packet(body)), Ok(vec![440, 9]));
        assert_eq!(
            handle().decode(SESSION, packet(vec![8, 77])),
            Err(Failure::Unconfirmed)
        );
        assert_eq!(
            handle().decode(SESSION, packet(vec![])),
            Err(Failure::Unconfirmed)
        );
    }

    #[test]
    fn discovery_limits_distinct_appids_and_discards_mixed_store_identifiers() {
        let app = |appid| Item {
            appid,
            ..Default::default()
        };
        let mut items = vec![
            app(0),
            app(u32::MAX),
            Item {
                package: 2,
                ..app(5)
            },
            Item {
                bundle: 2,
                ..app(6)
            },
            Item { tag: 3, ..app(7) },
            Item {
                creator: 4,
                ..app(8)
            },
            Item { hub: 5, ..app(9) },
            Item {
                sale_page: 6,
                ..app(10)
            },
            app(99),
            app(99),
        ];
        items.extend((1..=98).rev().map(app));
        let response = Selection { items }.encode_to_vec();
        let expected = (1..=99).rev().take(LIMIT).collect::<Vec<_>>();
        assert_eq!(handle().decode(SESSION, packet(response)), Ok(expected));
    }

    #[test]
    fn discovery_rejects_mismatched_closed_or_unconfirmed_cm_sessions() {
        let api = handle();
        let mut state = ConnectionState {
            steamid: Some(OWNER),
            client_session_id: Some(SESSION),
            ..Default::default()
        };
        assert_eq!(api.session(&state), Ok(SESSION));
        state.steamid = Some(OWNER + 1);
        assert_eq!(api.session(&state), Err(Failure::Disconnected));
        state.steamid = Some(OWNER);
        state.client_session_id = None;
        assert_eq!(api.session(&state), Err(Failure::Disconnected));
        state.client_session_id = Some(SESSION);
        state.close_reason = Some("fixture".into());
        assert_eq!(api.session(&state), Err(Failure::Disconnected));

        let reply = || packet(vec![18, 2, 8, 1]);
        let mut other = reply();
        other.header.steamid = Some(OWNER + 1);
        assert_eq!(api.decode(SESSION, other), Err(Failure::Disconnected));
        assert_eq!(api.decode(SESSION + 1, reply()), Err(Failure::Disconnected));
        let mut foreign = reply();
        foreign.header.target_job_name = Some("Other.Read#1".into());
        assert_eq!(api.decode(SESSION, foreign), Err(Failure::Unconfirmed));
        let mut wrong = reply();
        wrong.emsg = EMsg::ServiceMethod.raw();
        assert_eq!(api.decode(SESSION, wrong), Err(Failure::Unconfirmed));
        let mut missing = reply();
        missing.header.eresult = None;
        assert_eq!(api.decode(SESSION, missing), Err(Failure::Unconfirmed));
        let mut denied = reply();
        denied.header.eresult = Some(15);
        assert_eq!(api.decode(SESSION, denied), Err(Failure::Rejected(15)));
        assert_eq!(
            api.decode(SESSION, packet(vec![18, 4, 8])),
            Err(Failure::Unconfirmed)
        );
        assert_eq!(
            api.decode(SESSION, packet(vec![0; MAX_REPLY + 1])),
            Err(Failure::Unconfirmed)
        );
    }

    #[tokio::test]
    async fn discovery_cannot_read_other_owners_or_detached_logins() {
        let api = handle();
        let other = Discovery {
            owner: OWNER + 1,
            ..api.clone()
        };
        assert!(api.same_session(&api.clone()));
        assert!(!api.same_session(&other));
        assert_eq!(api.list(OWNER + 1).await, Err(Failure::Disconnected));
        assert_eq!(api.list(OWNER).await, Err(Failure::Disconnected));
        assert!(SteamClient::new().discovery(OWNER).is_none());
    }
}
