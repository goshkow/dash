//! Read Steam's per-app friend groups for the current CM login.
//! https://github.com/SteamTracking/Protobufs/blob/master/steam/steammessages_player.steamclient.proto
use crate::{
    discovery::{Discovery, Failure},
    is_person,
};
use prost::Message;
use std::collections::HashSet;

const METHOD: &str = "Player.GetFriendsGameplayInfo#1";

#[derive(Message)]
struct Query {
    #[prost(uint32, required, tag = "1")]
    appid: u32,
    #[prost(bool, required, tag = "2")]
    include_family_licenses: bool,
}

fn query(appid: u32) -> Result<Query, Failure> {
    if matches!(appid, 0 | u32::MAX) {
        return Err(Failure::Unconfirmed);
    }
    Ok(Query {
        appid,
        include_family_licenses: false,
    })
}

#[derive(Message)]
#[prost(skip_debug)]
struct Person {
    #[prost(fixed64, optional, tag = "1")]
    steamid: Option<u64>,
}

// Playing, recently played and played ever (fields 2–4) do not prove ownership.
#[derive(Message)]
#[prost(skip_debug)]
struct Reply {
    #[prost(message, optional, tag = "1")]
    viewer: Option<Person>,
    #[prost(message, repeated, tag = "5")]
    owns: Vec<Person>,
    #[prost(message, repeated, tag = "6")]
    in_wishlist: Vec<Person>,
}

#[derive(Default)]
pub struct Interest {
    pub owners: HashSet<u64>,
    pub wishlist: HashSet<u64>,
}

impl Reply {
    fn groups(self, owner: u64) -> Result<Interest, Failure> {
        if self
            .viewer
            .and_then(|p| p.steamid)
            .is_some_and(|id| id != owner)
        {
            return Err(Failure::Disconnected);
        }
        let ids = |rows: Vec<Person>| {
            rows.into_iter()
                .filter_map(|row| row.steamid)
                .filter(|&id| id != owner && is_person(id))
                .collect()
        };
        Ok(Interest {
            owners: ids(self.owns),
            wishlist: ids(self.in_wishlist),
        })
    }
}

impl Discovery {
    pub async fn interest(&self, owner: u64, appid: u32) -> Result<Interest, Failure> {
        self.read::<Reply>(owner, METHOD, &query(appid)?)
            .await?
            .groups(owner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u64 = 0x0110_0001_0000_0012;

    #[test]
    fn only_explicit_ownership_and_wishlist_groups_survive() {
        assert_eq!(METHOD, "Player.GetFriendsGameplayInfo#1");
        assert_eq!(query(440).unwrap().encode_to_vec(), [8, 184, 3, 16, 0]);
        assert!(query(0).is_err() && query(u32::MAX).is_err());
        let mut bytes = vec![];
        for (field, id) in [
            (1, OWNER),
            (2, OWNER + 1),
            (3, OWNER + 2),
            (4, OWNER + 3),
            (5, OWNER + 4),
            (5, OWNER + 4),
            (5, OWNER),
            (6, OWNER + 5),
            (6, 0),
            (6, 25),
        ] {
            bytes.extend([field << 3 | 2, 9, 9]);
            bytes.extend(id.to_le_bytes());
        }
        let groups = Reply::decode(&*bytes).unwrap().groups(OWNER).unwrap();
        assert_eq!(groups.owners, HashSet::from([OWNER + 4]));
        assert_eq!(groups.wishlist, HashSet::from([OWNER + 5]));
    }

    #[test]
    fn rejects_different_viewer_and_accepts_hidden_or_empty_groups() {
        let reply = Reply {
            viewer: Some(Person {
                steamid: Some(OWNER + 1),
            }),
            ..Default::default()
        };
        assert!(matches!(reply.groups(OWNER), Err(Failure::Disconnected)));
        let empty = Reply::default().groups(OWNER).unwrap();
        assert!(empty.owners.is_empty() && empty.wishlist.is_empty());
    }
}
