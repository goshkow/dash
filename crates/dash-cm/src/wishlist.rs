//! Personal Steam wishlist, bound to the exact CM login which created this handle.
use super::{
    CMsgProtoBufHeader, Connection, Duration, EMsg, Mutex, SteamClient, is_person, timeout,
};
use prost::Message;
use std::sync::{Arc, Weak};
use steam_cm_protocol::{connection::ConnectionState, message::Packet};

#[derive(Clone)]
pub struct Wishlist {
    connection: Weak<Mutex<Connection>>,
    owner: u64,
}

impl SteamClient {
    pub fn wishlist(&self, owner: u64) -> Option<Wishlist> {
        Some(Wishlist {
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

#[derive(Clone, Message)]
struct Lookup {
    #[prost(fixed64, required, tag = "1")]
    steamid: u64,
}
#[derive(Clone, Message)]
struct Edit {
    #[prost(uint32, required, tag = "1")]
    appid: u32,
}
#[derive(Clone, Message)]
struct Count {
    #[prost(uint32, optional, tag = "1")]
    count: Option<u32>,
}
#[derive(Clone, Message)]
struct Rows {
    #[prost(message, repeated, tag = "1")]
    items: Vec<Item>,
}
#[derive(Clone, Copy, Message)]
struct Item {
    #[prost(uint32, tag = "1")]
    appid: u32,
    #[prost(uint32, tag = "2")]
    priority: u32,
    #[prost(uint32, tag = "3")]
    added: u32,
}

fn verified(mut rows: Rows, change: Option<(u32, bool)>) -> Result<Vec<u32>, Failure> {
    rows.items
        .sort_by_key(|r| (std::cmp::Reverse(r.added), r.priority, r.appid));
    let mut ids = std::collections::HashSet::new();
    let result = rows
        .items
        .into_iter()
        .filter_map(|r| {
            (r.appid != 0 && r.appid != u32::MAX && ids.insert(r.appid)).then_some(r.appid)
        })
        .collect();
    if change.is_some_and(|(id, add)| ids.contains(&id) != add) {
        return Err(Failure::Unconfirmed);
    }
    Ok(result)
}

impl Wishlist {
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
        name: &str,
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
            || packet
                .target_job_name()
                .is_some_and(|method| method != name)
            || packet.body.len() > 2 * 1024 * 1024
        {
            return Err(Failure::Unconfirmed);
        }
        match packet.header.eresult {
            Some(1) => packet.decode_body::<T>().map_err(|_| Failure::Unconfirmed),
            Some(code) if code > 0 && !matches!(code, 16 | 22) => Err(Failure::Rejected(code)),
            _ => Err(Failure::Unconfirmed),
        }
    }

    // Both Wishlist and AccountCart use the login bound to this weak handle.
    pub(super) async fn call<T: Message + Default>(
        &self,
        owner: u64,
        name: &'static str,
        request: &impl Message,
    ) -> Result<T, Failure> {
        if self.owner != owner || !is_person(owner) {
            return Err(Failure::Disconnected);
        }
        let (session, rx) = {
            let conn = self.connection.upgrade().ok_or(Failure::Disconnected)?;
            let c = conn.lock().await;
            let session = self.session(&c.state_snapshot().await)?;
            let header = CMsgProtoBufHeader {
                steamid: Some(owner),
                client_sessionid: Some(session),
                target_job_name: Some(name.into()),
                ..Default::default()
            };
            let rx = c
                .send_request(EMsg::ServiceMethodCallFromClient, header, request)
                .await
                .map_err(|_| Failure::Disconnected)?;
            (session, rx)
        };
        let packet = rx
            .await
            .map_err(|_| Failure::Disconnected)?
            .map_err(|_| Failure::Unconfirmed)?;
        let conn = self.connection.upgrade().ok_or(Failure::Disconnected)?;
        if self.session(&conn.lock().await.state_snapshot().await)? != session {
            return Err(Failure::Disconnected);
        }
        self.response(session, name, packet)
    }

    /// Never replay a mutation on timeout. A fresh read must confirm membership.
    pub async fn sync(&self, owner: u64, change: Option<(u32, bool)>) -> Result<Vec<u32>, Failure> {
        if matches!(change, Some((0 | u32::MAX, _))) {
            return Err(Failure::Disconnected);
        }
        timeout(Duration::from_secs(14), async {
            if let Some((appid, add)) = change {
                let name = if add {
                    "Wishlist.AddToWishlist#1"
                } else {
                    "Wishlist.RemoveFromWishlist#1"
                };
                self.call::<Count>(owner, name, &Edit { appid }).await?;
            }
            let rows = self
                .call(owner, "Wishlist.GetWishlist#1", &Lookup { steamid: owner })
                .await?;
            verified(rows, change)
        })
        .await
        .map_err(|_| Failure::Unconfirmed)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cart_and_wishlist_require_the_bound_login_and_a_confirmed_reply() {
        let owner = 0x0110_0001_0000_0012;
        let handle = Wishlist {
            connection: Weak::new(),
            owner,
        };
        let mut state = ConnectionState {
            steamid: Some(owner),
            client_session_id: Some(31),
            ..Default::default()
        };
        assert_eq!(handle.session(&state), Ok(31));
        state.steamid = Some(owner + 1);
        assert_eq!(handle.session(&state), Err(Failure::Disconnected));
        state.steamid = Some(owner);
        state.close_reason = Some("fixture".into());
        assert_eq!(handle.session(&state), Err(Failure::Disconnected));

        let name = "AccountCart.AddItemsToCart#1";
        let mut packet = Packet {
            emsg: EMsg::ServiceMethodResponse.raw(),
            header: CMsgProtoBufHeader {
                steamid: Some(owner),
                client_sessionid: Some(31),
                target_job_name: Some(name.into()),
                jobid_target: Some(54),
                eresult: Some(1),
                ..Default::default()
            },
            body: vec![8, 42].into(),
        };
        let decode = |packet| handle.response::<Count>(31, name, packet).map(|p| p.count);
        assert_eq!(decode(packet.clone()), Ok(Some(42)));
        for (code, failure) in [
            (None, Failure::Unconfirmed),
            (Some(0), Failure::Unconfirmed),
            (Some(16), Failure::Unconfirmed),
            (Some(22), Failure::Unconfirmed),
            (Some(15), Failure::Rejected(15)),
        ] {
            packet.header.eresult = code;
            assert_eq!(decode(packet.clone()), Err(failure));
        }
        packet.header.eresult = Some(1);
        packet.header.steamid = Some(owner + 1);
        assert_eq!(decode(packet.clone()), Err(Failure::Disconnected));
        packet.header.steamid = Some(owner);
        packet.header.client_sessionid = Some(32);
        assert_eq!(decode(packet.clone()), Err(Failure::Disconnected));
        packet.header.client_sessionid = Some(31);
        packet.header.target_job_name = Some("Wishlist.GetWishlist#1".into());
        assert_eq!(decode(packet), Err(Failure::Unconfirmed));
    }

    #[test]
    fn wishlist_wire_owner_and_edits() {
        let owner = 0x0110_0001_0000_0012;
        assert_eq!(
            Lookup { steamid: owner }.encode_to_vec(),
            [9, 18, 0, 0, 0, 1, 0, 16, 1]
        );
        assert_eq!(Edit { appid: 440 }.encode_to_vec(), [8, 184, 3]);
        let rows = Rows::decode(&[10, 4, 8, 2, 24, 1, 10, 4, 8, 5, 24, 3, 10, 2, 8, 5, 10, 0][..])
            .unwrap();
        assert_eq!(verified(rows.clone(), Some((5, true))), Ok(vec![5, 2]));
        assert_eq!(
            verified(rows.clone(), Some((5, false))),
            Err(Failure::Unconfirmed)
        );
        assert_eq!(verified(rows, Some((3, true))), Err(Failure::Unconfirmed));
        assert_eq!(verified(Rows::default(), Some((2, false))), Ok(vec![]));
    }
}
