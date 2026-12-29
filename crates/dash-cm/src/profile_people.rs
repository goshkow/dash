//! Public names and avatars for one page of Steam Community authors.
//! https://github.com/SteamTracking/Protobufs/blob/master/steam/steammessages_player.steamclient.proto#L57-L105
use crate::{
    discovery::{Discovery, Failure},
    is_person, persona,
};
use prost::Message;
use std::fmt::Write;

const METHOD: &str = "Player.GetPlayerLinkDetails#1";
const LIMIT: usize = 32;

pub struct Person {
    pub id: u64,
    pub name: String,
    pub avatar: String,
}

#[derive(Message)]
struct Query {
    #[prost(uint64, repeated, packed = "false", tag = "1")]
    ids: Vec<u64>,
}

impl Query {
    fn new(ids: &[u64]) -> Result<Self, Failure> {
        if ids.is_empty() || ids.len() > LIMIT || !ids.iter().copied().all(is_person) {
            return Err(Failure::Unconfirmed);
        }
        let mut ids = ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        Ok(Self { ids })
    }
}

#[derive(Message)]
#[prost(skip_debug)]
struct Reply {
    #[prost(message, repeated, tag = "1")]
    accounts: Vec<Account>,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Account {
    // Omit private_data entirely, including the account login name.
    #[prost(message, optional, tag = "1")]
    public: Option<Public>,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Public {
    #[prost(fixed64, required, tag = "1")]
    id: u64,
    #[prost(bytes, tag = "9")]
    digest: Vec<u8>,
    #[prost(string, tag = "10")]
    name: String,
    #[prost(bool, tag = "12")]
    restricted: bool,
}

fn avatar(digest: &[u8]) -> String {
    if digest.len() != 20 || digest.iter().all(|&b| b == 0) {
        return String::new();
    }
    let mut url = String::from("https://avatars.steamstatic.com/");
    for b in digest {
        let _ = write!(url, "{b:02x}");
    }
    url.push_str("_medium.jpg");
    url
}

impl Reply {
    fn people(self, query: &Query) -> Result<Vec<Person>, Failure> {
        if self.accounts.len() > query.ids.len() {
            return Err(Failure::Unconfirmed);
        }
        let mut people = Vec::new();
        let mut seen = [false; LIMIT];
        for row in self.accounts.into_iter().filter_map(|a| a.public) {
            let index = query
                .ids
                .binary_search(&row.id)
                .map_err(|_| Failure::Unconfirmed)?;
            if seen[index] {
                return Err(Failure::Unconfirmed);
            }
            seen[index] = true;
            if !row.restricted && persona::valid_name(row.name.trim()) {
                people.push(Person {
                    id: row.id,
                    name: row.name.trim().to_owned(),
                    avatar: avatar(&row.digest),
                });
            }
        }
        Ok(people)
    }
}

impl Discovery {
    /// Resolve up to 32 individual Steam IDs. Match results by ID, never by order.
    pub async fn profile_people(&self, owner: u64, ids: &[u64]) -> Result<Vec<Person>, Failure> {
        let query = Query::new(ids)?;
        self.read::<Reply>(owner, METHOD, &query)
            .await?
            .people(&query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: u64 = 0x0110_0001_0000_0012;

    #[test]
    fn query_uses_distinct_unpacked_uint64_individual_ids() {
        assert_eq!(METHOD, "Player.GetPlayerLinkDetails#1");
        assert_eq!(
            Query::new(&[ID + 1, ID, ID]).unwrap().encode_to_vec(),
            [
                8, 146, 128, 128, 128, 144, 128, 128, 136, 1, 8, 147, 128, 128, 128, 144, 128, 128,
                136, 1
            ]
        );
        assert!(Query::new(&[]).is_err());
        assert!(Query::new(&[ID, 42]).is_err());
        assert!(Query::new(&[ID; LIMIT + 1]).is_err());
    }

    #[test]
    fn decodes_only_public_identity_not_private_login() {
        let mut wire = vec![10, 46, 10, 36, 9];
        wire.extend(ID.to_le_bytes());
        wire.extend([74, 20]);
        wire.extend([0xab; 20]);
        wire.extend(b"\x52\x03Ada\x12\x06\x4a\x04user");
        let query = Query::new(&[ID, ID + 1]).unwrap();
        let rows = Reply::decode(&*wire).unwrap().people(&query).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, ID);
        assert_eq!(rows[0].name, "Ada");
        assert_eq!(
            rows[0].avatar,
            format!(
                "https://avatars.steamstatic.com/{}_medium.jpg",
                "ab".repeat(20)
            )
        );
        // A private record alone never produces a display identity.
        let reply = Reply::decode(&b"\x0a\x08\x12\x06\x4a\x04user"[..]).unwrap();
        assert!(reply.people(&query).unwrap().is_empty());
    }

    #[test]
    fn refuses_ambiguous_or_unrequested_ids_and_omits_restricted_details() {
        let query = Query::new(&[ID, ID + 1]).unwrap();
        let account = |id, name: &str, restricted| Account {
            public: Some(Public {
                id,
                name: name.into(),
                restricted,
                digest: vec![1; 19],
            }),
        };
        let resolve = |accounts| Reply { accounts }.people(&query);
        assert!(resolve(vec![account(ID + 2, "Bob", false)]).is_err());
        assert!(resolve(vec![account(ID, "A", false), account(ID, "B", false)]).is_err());
        let rows = resolve(vec![account(ID, "X", true), account(ID + 1, "X\nY", false)]).unwrap();
        assert!(rows.is_empty());
        let rows = resolve(vec![account(ID + 1, "Юля", false)]).unwrap();
        assert_eq!(rows[0].name, "Юля");
        assert!(rows[0].avatar.is_empty());
        assert!(avatar(&[0; 20]).is_empty());
    }
}
