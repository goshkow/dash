//! Games that Steam allows the signed-in user to see on a player's profile.
//! https://github.com/SteamTracking/Protobufs/blob/master/steam/steammessages_player.steamclient.proto#L111-L148
use crate::{
    discovery::{Discovery, Failure},
    is_person,
};
use prost::{
    Message,
    encoding::{self, DecodeContext, WireType},
};
use std::collections::HashSet;

pub(super) const METHOD: &str = "Player.GetOwnedGames#1";
const MAX_GAMES: usize = 65_536;
const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub struct Item {
    pub app: u32,
    pub title: String,
    pub minutes: Option<u32>,
    pub recent: Option<u32>,
    pub last: u64,
    /// Validated community icon hash or an empty string. Never a URL.
    pub icon: String,
}

#[derive(Message)]
struct Query {
    #[prost(uint64, required, tag = "1")]
    player: u64,
    #[prost(bool, required, tag = "2")]
    app_info: bool,
    #[prost(bool, required, tag = "3")]
    include_played_free: bool,
    #[prost(string, required, tag = "7")]
    language: String,
}

impl Query {
    fn new(player: u64) -> Result<Self, Failure> {
        if !is_person(player) {
            return Err(Failure::Unconfirmed);
        }
        Ok(Self {
            player,
            app_info: true,
            include_played_free: true,
            language: "russian".into(),
        })
    }
}

#[derive(Message)]
#[prost(skip_debug)]
struct Reply {
    #[prost(uint32, optional, tag = "1")]
    count: Option<u32>,
    #[prost(message, repeated, tag = "2")]
    games: Vec<Game>,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Game {
    #[prost(int32, tag = "1")]
    app: i32,
    #[prost(string, tag = "2")]
    title: String,
    #[prost(int32, optional, tag = "3")]
    recent: Option<i32>,
    #[prost(int32, optional, tag = "4")]
    minutes: Option<i32>,
    #[prost(string, tag = "5")]
    icon: String,
    #[prost(uint32, tag = "11")]
    last: u32,
}

// Unlike the small discovery queries, this reply can include a user's entire
// library. Count length-delimited records before prost allocates a Vec<Game>.
pub(super) fn bounded(mut raw: &[u8]) -> bool {
    if raw.len() > MAX_BYTES {
        return false;
    }
    let mut count = 0;
    while !raw.is_empty() {
        let Ok((tag, wire)) = encoding::decode_key(&mut raw) else {
            return false;
        };
        if tag == 2 {
            count += 1;
            if count > MAX_GAMES || wire != WireType::LengthDelimited {
                return false;
            }
        }
        if encoding::skip_field(wire, tag, &mut raw, DecodeContext::default()).is_err() {
            return false;
        }
    }
    true
}

impl Reply {
    fn items(self) -> Result<Vec<Item>, Failure> {
        if self.games.len() > MAX_GAMES
            || self
                .count
                .is_some_and(|n| n as usize > MAX_GAMES || n == 0 && !self.games.is_empty())
        {
            return Err(Failure::Unconfirmed);
        }
        let mut seen = HashSet::with_capacity(self.games.len());
        let mut items = Vec::with_capacity(self.games.len());
        for game in self.games {
            let title = game.title.trim();
            if game.app <= 0
                || title.is_empty()
                || title.len() > 1024
                || title.chars().any(|c| {
                    c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
                || !seen.insert(game.app)
            {
                continue;
            }
            let icon = if game.icon.len() == 40
                && game.icon.bytes().all(|c| c.is_ascii_hexdigit())
                && game.icon.bytes().any(|c| c != b'0')
            {
                game.icon.to_ascii_lowercase()
            } else {
                String::new()
            };
            items.push(Item {
                app: game.app as u32,
                title: title.into(),
                minutes: game.minutes.and_then(|m| m.try_into().ok()),
                recent: game.recent.and_then(|m| m.try_into().ok()),
                last: game.last.into(),
                icon,
            });
        }
        Ok(items)
    }
}

impl Discovery {
    /// Only the request body identifies the profile being visited. The
    /// connection and response headers must still identify the viewer.
    pub async fn profile_games(&self, player: u64) -> Result<Vec<Item>, Failure> {
        self.read::<Reply>(self.account_id(), METHOD, &Query::new(player)?)
            .await?
            .items()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_targets_an_individual_and_only_requests_profile_metadata() {
        assert_eq!(METHOD, "Player.GetOwnedGames#1");
        let player = 0x0110_0001_0000_0012;
        assert_eq!(
            Query::new(player).unwrap().encode_to_vec(),
            [
                8, 146, 128, 128, 128, 144, 128, 128, 136, 1, 16, 1, 24, 1, 58, 7, b'r', b'u',
                b's', b's', b'i', b'a', b'n',
            ]
        );
        assert!(Query::new(0).is_err());
        assert!(Query::new(42).is_err());
        assert!(Query::new(0x0170_0000_0000_0012).is_err());
    }

    #[test]
    fn wire_keeps_total_recent_last_played_and_missing_time_distinct() {
        let mut wire = vec![
            8, 2, 18, 57, 8, 184, 3, 18, 3, b'T', b'F', b'2', 24, 9, 32, 90, 42, 40,
        ];
        wire.extend([b'F'; 40]);
        wire.extend([88, 128, 1, 18, 8, 8, 218, 5, 18, 3, b'C', b'S', b'2']);
        assert!(bounded(&wire));
        let rows = Reply::decode(&*wire).unwrap().items().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].app, rows[0].last), (440, 128));
        assert_eq!((rows[0].minutes, rows[0].recent), (Some(90), Some(9)));
        assert_eq!(rows[0].title, "TF2");
        assert_eq!(rows[0].icon, "f".repeat(40));
        assert_eq!((rows[1].app, rows[1].last), (730, 0));
        assert_eq!((rows[1].minutes, rows[1].recent), (None, None));
    }

    #[test]
    fn bad_rows_cannot_supply_urls_duplicate_apps_or_negative_minutes() {
        let game = |app, title: &str| Game {
            app,
            title: title.into(),
            icon: "https://invalid.example/file".into(),
            minutes: Some(-1),
            recent: Some(0),
            ..Default::default()
        };
        let mut data = Reply {
            count: Some(0),
            games: vec![
                game(0, "Invalid"),
                game(-1, "Invalid"),
                game(42, "  "),
                game(42, "A\u{202e}B"),
                game(42, " Game "),
                game(42, "Duplicate"),
            ],
        };
        assert!(
            Reply::decode(&*data.encode_to_vec())
                .unwrap()
                .items()
                .is_err()
        );
        data.count = Some(data.games.len() as u32);
        let rows = data.items().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Game");
        assert!(rows[0].icon.is_empty());
        assert_eq!((rows[0].minutes, rows[0].recent), (None, Some(0)));
    }

    #[test]
    fn games_preflight_bounds_allocations_even_for_empty_repeated_messages() {
        assert!(!bounded(&[16, 1]));
        assert!(!bounded(&[18, 2, 8]));
        assert!(!bounded(&[18, 0].repeat(MAX_GAMES + 1)));
        assert!(!bounded(&vec![0; MAX_BYTES + 1]));
    }
}
