//! One read-only page of the signed-in Steam user's inventory.
//! Wire fields follow steammessages_econ.steamclient.proto in
//! aurelia-steam-vent-proto-steam 0.6.1. No trade, action or price fields.
use super::{
    CMsgProtoBufHeader, Connection, Duration, EMsg, Mutex, SteamClient, is_person, timeout,
};
use prost::Message;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
};
use steam_cm_protocol::{connection::ConnectionState, message::Packet};
use tokio::sync::Semaphore;

const METHOD: &str = "Econ.GetInventoryItemsWithDescriptions#1";
const PAGE_SIZE: usize = 100;
const MAX_REPLY: usize = 2 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(12);

#[derive(Clone)]
pub struct Econ {
    owner: u64,
    connection: Weak<Mutex<Connection>>,
    reads: Arc<Semaphore>,
}

impl std::fmt::Debug for Econ {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Econ").finish_non_exhaustive()
    }
}

impl SteamClient {
    pub fn econ(&self, owner: u64) -> Option<Econ> {
        if !is_person(owner) {
            return None;
        }
        Some(Econ {
            owner,
            connection: Arc::downgrade(self.connection.as_ref()?),
            reads: Arc::new(Semaphore::new(3)),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Disconnected,
    Busy,
    RateLimited,
    Rejected(i32),
    Unconfirmed,
}

type Result<T> = std::result::Result<T, Failure>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub asset: u64,
    pub class: u64,
    pub instance: u64,
    /// All game references are exclusion hints only. A fee recipient need not match a game's tag.
    pub games: Vec<(u32, String)>,
    pub amount: u64,
    pub name: String,
    pub kind: String,
    pub description: String,
    /// Opaque Steam economy image key only. Never an arbitrary URL or path.
    pub icon: String,
    pub color: Option<u32>,
    pub quality: String,
    pub tags: Vec<String>,
    pub tradable: bool,
    pub marketable: bool,
    /// Exact, untranslated listing identifier. Never derive it from a display name.
    pub market_hash_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub items: Vec<Item>,
    pub next: Option<u64>,
    pub total: Option<u32>,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Request {
    #[prost(fixed64, required, tag = "1")]
    owner: u64,
    #[prost(uint32, required, tag = "2")]
    app: u32,
    #[prost(uint64, required, tag = "3")]
    context: u64,
    #[prost(bool, required, tag = "4")]
    descriptions: bool,
    #[prost(string, required, tag = "5")]
    language: String,
    #[prost(uint64, optional, tag = "8")]
    cursor: Option<u64>,
    #[prost(int32, required, tag = "9")]
    count: i32,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Reply {
    #[prost(message, repeated, tag = "1")]
    assets: Vec<Asset>,
    #[prost(message, repeated, tag = "2")]
    descriptions: Vec<Description>,
    #[prost(message, repeated, tag = "3")]
    missing: Vec<Asset>,
    #[prost(bool, tag = "4")]
    more: bool,
    #[prost(uint64, optional, tag = "5")]
    last: Option<u64>,
    #[prost(uint32, optional, tag = "6")]
    total: Option<u32>,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Asset {
    #[prost(uint32, tag = "1")]
    app: u32,
    #[prost(uint64, tag = "2")]
    context: u64,
    #[prost(uint64, tag = "3")]
    asset: u64,
    #[prost(uint64, tag = "4")]
    class: u64,
    #[prost(uint64, tag = "5")]
    instance: u64,
    #[prost(int64, tag = "7")]
    amount: i64,
    #[prost(bool, tag = "8")]
    missing: bool,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Description {
    #[prost(int32, tag = "1")]
    app: i32,
    #[prost(uint64, tag = "2")]
    class: u64,
    #[prost(uint64, tag = "3")]
    instance: u64,
    #[prost(string, tag = "6")]
    icon: String,
    #[prost(string, tag = "7")]
    large: String,
    #[prost(message, repeated, tag = "8")]
    lines: Vec<Line>,
    #[prost(bool, tag = "9")]
    tradable: bool,
    #[prost(string, tag = "14")]
    name: String,
    #[prost(string, tag = "15")]
    color: String,
    #[prost(string, tag = "16")]
    kind: String,
    #[prost(string, tag = "17")]
    market_name: String,
    #[prost(string, tag = "18")]
    market_hash_name: String,
    #[prost(bool, tag = "25")]
    marketable: bool,
    #[prost(message, repeated, tag = "26")]
    tags: Vec<Tag>,
    #[prost(int32, optional, tag = "28")]
    market_fee_app: Option<i32>,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Line {
    #[prost(string, tag = "1")]
    kind: String,
    #[prost(string, tag = "2")]
    value: String,
    #[prost(string, tag = "4")]
    label: String,
}

#[derive(Message)]
#[prost(skip_debug)]
struct Tag {
    #[prost(uint32, optional, tag = "1")]
    app: Option<u32>,
    #[prost(string, tag = "2")]
    category: String,
    #[prost(string, tag = "3")]
    internal_name: String,
    #[prost(string, tag = "5")]
    name: String,
    #[prost(string, tag = "6")]
    color: String,
}

fn text(raw: &str, limit: usize) -> String {
    let raw = raw
        .chars()
        .take(limit * 8)
        .collect::<String>()
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    let mut plain = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<'
            && chars
                .peek()
                .is_some_and(|&c| c.is_ascii_alphabetic() || matches!(c, '/' | '!'))
        {
            chars.find(|c| *c == '>');
            plain.push(' ');
        } else if c.is_control()
            || matches!(c,'\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
        {
            plain.push(' ');
        } else {
            plain.push(c);
        }
    }
    plain
        .split_whitespace()
        .filter(|s| !s.contains("://") && !s.starts_with("www."))
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

fn rgb(raw: &str) -> Option<u32> {
    let raw = raw.strip_prefix('#').unwrap_or(raw);
    if raw.len() != 6 || !raw.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(raw, 16).ok()
}

fn icon_key(raw: &str) -> bool {
    (1..=1024).contains(&raw.len())
        && raw
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

impl Description {
    fn games(&self, app: u32) -> Vec<(u32, String)> {
        let mut hints = Vec::new();
        if let Some(id) = self.market_fee_app.filter(|id| *id > 0 && *id != 753) {
            hints.push((id as u32, String::new()));
        }
        for tag in &self.tags {
            if !tag.category.eq_ignore_ascii_case("game") || tag.app.is_some_and(|id| id != app) {
                continue;
            }
            let id = tag
                .internal_name
                .strip_prefix("app_")
                .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|id| !matches!(*id, 0 | 753 | u32::MAX))
                .unwrap_or_default();
            let title = text(&tag.name, 160);
            if id > 0 || !title.is_empty() {
                hints.push((id, title));
            }
        }
        hints
    }

    fn item(&self, app: u32) -> Result<Item> {
        if self.app != app as i32
            || !valid_id(self.class)
            || self.instance == u64::MAX
            || self.tags.len() > 128
        {
            return Err(Failure::Unconfirmed);
        }
        let name = [&self.name, &self.market_name, &self.market_hash_name]
            .into_iter()
            .map(|s| text(s, 160))
            .find(|s| !s.is_empty())
            .ok_or(Failure::Unconfirmed)?;
        let mut item = Item {
            class: self.class,
            instance: self.instance,
            games: self.games(app),
            name,
            kind: text(&self.kind, 120),
            icon: [&self.large, &self.icon]
                .into_iter()
                .find(|s| icon_key(s))
                .cloned()
                .unwrap_or_default(),
            color: rgb(&self.color),
            tradable: self.tradable,
            marketable: self.marketable,
            market_hash_name: (self.marketable
                && !self.market_hash_name.trim().is_empty()
                && self.market_hash_name.len() <= 512
                && !self
                    .market_hash_name
                    .split(['/', '\\'])
                    .any(|part| matches!(part, "." | ".."))
                && !self.market_hash_name.chars().any(char::is_control))
            .then(|| self.market_hash_name.clone()),
            ..Default::default()
        };
        let mut priority = 0;
        let mut color = None;
        for tag in self.tags.iter().take(48) {
            if tag.app.is_some_and(|id| id != app) {
                continue;
            }
            let name = text(&tag.name, 80);
            if name.is_empty() {
                continue;
            }
            let rank = match tag.category.to_ascii_lowercase().as_str() {
                "quality" => 3,
                "rarity" => 2,
                "cardborder" | "droprate" => 1,
                _ => 0,
            };
            if rank > priority {
                priority = rank;
                item.quality = name.clone();
                color = rgb(&tag.color);
            }
            if item.tags.len() < 24 && !item.tags.contains(&name) {
                item.tags.push(name);
            }
        }
        item.color = item.color.or(color);
        let lines = self
            .lines
            .iter()
            .take(32)
            .filter(|line| matches!(line.kind.as_str(), "" | "text" | "html"))
            .map(|line| format!("{} {}", text(&line.label, 80), text(&line.value, 480)))
            .collect::<Vec<_>>()
            .join(" ");
        item.description = text(&lines, 768);
        Ok(item)
    }
}

fn valid_id(id: u64) -> bool {
    !matches!(id, 0 | u64::MAX)
}

impl Request {
    fn new(owner: u64, app: u32, context: u64, cursor: Option<u64>) -> Result<Self> {
        if !is_person(owner) {
            return Err(Failure::Disconnected);
        }
        if app == 0
            || app > i32::MAX as u32
            || !valid_id(context)
            || cursor.is_some_and(|id| !valid_id(id))
        {
            return Err(Failure::Unconfirmed);
        }
        Ok(Self {
            owner,
            app,
            context,
            cursor,
            descriptions: true,
            language: "russian".into(),
            count: PAGE_SIZE as i32,
        })
    }

    fn session(&self, state: &ConnectionState) -> Result<i32> {
        if state.steamid != Some(self.owner) || state.close_reason.is_some() {
            return Err(Failure::Disconnected);
        }
        state.client_session_id.ok_or(Failure::Disconnected)
    }

    fn decode(&self, session: i32, packet: Packet) -> Result<Page> {
        if packet.header.steamid.is_some_and(|id| id != self.owner)
            || packet
                .header
                .client_sessionid
                .is_some_and(|id| id != session)
        {
            return Err(Failure::Disconnected);
        }
        if packet.emsg != EMsg::ServiceMethodResponse.raw()
            || packet.jobid_target().is_none()
            || packet.target_job_name().is_some_and(|name| name != METHOD)
            || packet.body.len() > MAX_REPLY
        {
            return Err(Failure::Unconfirmed);
        }
        match packet.header.eresult {
            Some(1) => self.parse(
                packet
                    .decode_body::<Reply>()
                    .map_err(|_| Failure::Unconfirmed)?,
            ),
            Some(10) => Err(Failure::Busy),
            Some(84 | 96) => Err(Failure::RateLimited),
            Some(code) if code > 0 => Err(Failure::Rejected(code)),
            _ => Err(Failure::Unconfirmed),
        }
    }

    fn parse(&self, reply: Reply) -> Result<Page> {
        let n = reply.assets.len();
        if n > PAGE_SIZE || reply.descriptions.len() > n || !reply.missing.is_empty() {
            return Err(Failure::Unconfirmed);
        }
        if n == 0 {
            if self.cursor.is_some()
                || reply.total != Some(0)
                || reply.more
                || reply.last.unwrap_or(0) != 0
            {
                return Err(Failure::Unconfirmed);
            }
            return Ok(Page {
                items: Vec::new(),
                next: None,
                total: Some(0),
            });
        }
        let minimum = n as u32 + u32::from(self.cursor.is_some()) + u32::from(reply.more);
        if reply
            .total
            .is_some_and(|t| t < minimum || (self.cursor.is_none() && !reply.more && t != n as u32))
        {
            return Err(Failure::Unconfirmed);
        }
        let mut descriptions = HashMap::with_capacity(reply.descriptions.len());
        for desc in reply.descriptions {
            let key = (desc.class, desc.instance);
            if descriptions.insert(key, desc.item(self.app)?).is_some() {
                return Err(Failure::Unconfirmed);
            }
        }
        let mut ids = HashSet::with_capacity(n);
        let mut items = Vec::with_capacity(n);
        for asset in reply.assets {
            if asset.app != self.app
                || asset.context != self.context
                || asset.missing
                || !valid_id(asset.asset)
                || !ids.insert(asset.asset)
                || Some(asset.asset) == self.cursor
                || asset.amount <= 0
            {
                return Err(Failure::Unconfirmed);
            }
            let mut item = descriptions
                .get(&(asset.class, asset.instance))
                .ok_or(Failure::Unconfirmed)?
                .clone();
            item.asset = asset.asset;
            item.amount = asset.amount as u64;
            items.push(item);
        }
        let next = if reply.more {
            // Asset IDs are opaque cursors, not offsets in a sorted list.
            if reply.last != items.last().map(|i| i.asset) {
                return Err(Failure::Unconfirmed);
            }
            reply.last
        } else {
            None
        };
        Ok(Page {
            items,
            next,
            total: reply.total,
        })
    }
}

impl Econ {
    pub fn same_session(&self, other: &Self) -> bool {
        self.owner == other.owner && self.connection.ptr_eq(&other.connection)
    }

    /// None starts the list. Only pass a cursor from the same owner, app,
    /// context and connection. Recheck the UI selection before applying a page.
    pub async fn page(
        &self,
        owner: u64,
        appid: u32,
        context: u64,
        cursor: Option<u64>,
    ) -> Result<Page> {
        if owner != self.owner {
            return Err(Failure::Disconnected);
        }
        let request = Request::new(owner, appid, context, cursor)?;
        let _read = self.reads.try_acquire().map_err(|_| Failure::Busy)?;
        timeout(WAIT, async {
            let (session, rx) = {
                let connection = self.connection.upgrade().ok_or(Failure::Disconnected)?;
                let conn = connection.lock().await;
                let session = request.session(&conn.state_snapshot().await)?;
                let header = CMsgProtoBufHeader {
                    steamid: Some(owner),
                    client_sessionid: Some(session),
                    target_job_name: Some(METHOD.into()),
                    ..Default::default()
                };
                let rx = conn
                    .send_request(EMsg::ServiceMethodCallFromClient, header, &request)
                    .await
                    .map_err(|_| Failure::Disconnected)?;
                (session, rx)
            };
            // The CM reader matches the target job ID. Leave the connection
            // unlocked and drop the strong reference while waiting for it.
            let packet = rx
                .await
                .map_err(|_| Failure::Disconnected)?
                .map_err(|_| Failure::Unconfirmed)?;
            let connection = self.connection.upgrade().ok_or(Failure::Disconnected)?;
            if request.session(&connection.lock().await.state_snapshot().await)? != session {
                return Err(Failure::Disconnected);
            }
            request.decode(session, packet)
        })
        .await
        .map_err(|_| Failure::Unconfirmed)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u64 = 0x0110_0001_0000_0012;
    const SESSION: i32 = 19;
    const APP: u32 = 753;
    const CONTEXT: u64 = 6;

    fn query() -> Request {
        Request::new(OWNER, APP, CONTEXT, None).unwrap()
    }

    fn asset(id: u64) -> Asset {
        Asset {
            app: APP,
            context: CONTEXT,
            asset: id,
            class: 8,
            instance: 1,
            amount: 2,
            ..Default::default()
        }
    }

    fn desc() -> Description {
        Description {
            app: APP as i32,
            class: 8,
            instance: 1,
            name: "Предмет".into(),
            ..Default::default()
        }
    }

    fn one() -> Reply {
        Reply {
            assets: vec![asset(7)],
            descriptions: vec![desc()],
            total: Some(1),
            ..Default::default()
        }
    }

    fn packet(body: Vec<u8>) -> Packet {
        Packet {
            emsg: EMsg::ServiceMethodResponse.raw(),
            header: CMsgProtoBufHeader {
                steamid: Some(OWNER),
                client_sessionid: Some(SESSION),
                target_job_name: Some(METHOD.into()),
                jobid_target: Some(8),
                eresult: Some(1),
                ..Default::default()
            },
            body: body.into(),
        }
    }

    #[test]
    fn exact_read_only_wire_fields_and_response() {
        let next = Request::new(OWNER, APP, CONTEXT, Some(127)).unwrap();
        let mut bytes = vec![9];
        bytes.extend(OWNER.to_le_bytes());
        bytes.extend([16, 241, 5, 24, 6, 32, 1, 42, 7]);
        bytes.extend(b"russian");
        bytes.extend([64, 127, 72, 100]);
        assert_eq!(next.encode_to_vec(), bytes);
        assert!(!query().encode_to_vec().contains(&64));
        // Independent, unpacked proto2 fixture. Omitted instance IDs mean 0.
        let body = vec![
            10, 11, 8, 241, 5, 16, 6, 24, 7, 32, 8, 56, 2, 18, 13, 8, 241, 5, 16, 8, 114, 1, 65,
            72, 1, 200, 1, 1, 48, 1,
        ];
        let page = query().decode(SESSION, packet(body)).unwrap();
        assert_eq!(page.total, Some(1));
        let item = &page.items[0];
        assert_eq!(
            (item.asset, item.class, item.instance, item.amount),
            (7, 8, 0, 2)
        );
        assert!(item.tradable && item.marketable);
        assert_eq!(item.name, "A");
    }

    #[test]
    fn joins_exact_class_and_instance_in_asset_order() {
        let mut response = one();
        response.assets.extend([
            Asset {
                instance: 2,
                ..asset(5)
            },
            asset(3),
        ]);
        response.descriptions.insert(
            0,
            Description {
                instance: 2,
                name: "Синий".into(),
                ..desc()
            },
        );
        response.total = Some(5);
        response.more = true;
        response.last = Some(3);
        let page = query().parse(response).unwrap();
        assert_eq!(page.next, Some(3));
        assert_eq!(
            page.items
                .iter()
                .map(|i| (i.asset, i.name.as_str()))
                .collect::<Vec<_>>(),
            [(7, "Предмет"), (5, "Синий"), (3, "Предмет")]
        );
        let mut reply = one();
        reply.total = Some(5);
        let next = Request::new(OWNER, APP, CONTEXT, page.next).unwrap();
        assert_eq!(next.parse(reply).unwrap().next, None);
    }

    #[test]
    fn localizes_and_bounds_visible_details_without_action_links() {
        let item = Description {
            name: "   ".into(),
            market_name: " Луна &amp; звёзды ".into(),
            kind: "Коллекционная\nкарточка".into(),
            lines: vec![
                Line {
                    kind: "html".into(),
                    value: "<b>Первый</b>&nbsp;сезон \u{202e} https://invalid.tld".into(),
                    ..Default::default()
                },
                Line {
                    kind: "image".into(),
                    value: "private".into(),
                    ..Default::default()
                },
            ],
            icon: "valid_ABC-12".into(),
            large: "../foreign".into(),
            color: "zzffff".into(),
            tags: vec![
                Tag {
                    category: "rarity".into(),
                    name: "Редкая".into(),
                    ..Default::default()
                },
                Tag {
                    category: "Quality".into(),
                    name: "Особая".into(),
                    color: "F6d501".into(),
                    ..Default::default()
                },
                Tag {
                    name: "Особая".into(),
                    ..Default::default()
                },
                Tag {
                    app: Some(440),
                    name: "Чужая".into(),
                    ..Default::default()
                },
            ],
            ..desc()
        }
        .item(APP)
        .unwrap();
        assert_eq!(item.name, "Луна & звёзды");
        assert_eq!(item.kind, "Коллекционная карточка");
        assert_eq!(item.description, "Первый сезон");
        assert_eq!(item.icon, "valid_ABC-12");
        assert_eq!(item.color, Some(0xf6d501));
        assert_eq!(item.tags, ["Редкая", "Особая"]);
        assert_eq!(item.quality, "Особая");
        assert!(!icon_key("https://example.test/a"));
        assert!(!icon_key(&"a".repeat(1025)));
        assert_eq!(text(&"Ж".repeat(180), 160).chars().count(), 160);
    }

    #[test]
    fn market_identifiers_are_exact_and_optional() {
        let name = "★ M4A1-S | A & B (Factory New)";
        for (marketable, hash, expected) in [
            (true, name, Some(name)),
            (false, name, None),
            (true, "", None),
            (true, "..", None),
            (true, "../login", None),
            (true, "one\ntwo", None),
            (true, &"x".repeat(513), None),
        ] {
            let item = Description {
                marketable,
                market_hash_name: hash.into(),
                ..desc()
            }
            .item(APP)
            .unwrap();
            assert_eq!(item.name, "Предмет");
            assert_eq!(item.market_hash_name.as_deref(), expected);
        }
    }

    #[test]
    fn preserves_ambiguous_origins_for_exclusion_only() {
        let mut d = desc();
        assert!(d.games(APP).is_empty());
        d.market_fee_app = Some(753);
        assert!(d.games(APP).is_empty());
        d.market_fee_app = Some(440);
        d.tags.push(Tag {
            category: "Game".into(),
            internal_name: "app_730".into(),
            name: "Counter-Strike 2".into(),
            ..Default::default()
        });
        assert_eq!(
            d.item(APP).unwrap().games,
            [(440, String::new()), (730, "Counter-Strike 2".into())]
        );
        d.market_fee_app = None;
        for invalid in [
            "app_0",
            "app_753",
            "app_+730",
            "app_730x",
            "app_4294967296",
            "game_730",
            "730",
        ] {
            d.tags[0].internal_name = invalid.into();
            assert_eq!(d.games(APP), [(0, "Counter-Strike 2".into())]);
        }
    }

    #[test]
    fn only_a_confirmed_first_page_can_be_empty() {
        let empty = || Reply {
            total: Some(0),
            ..Default::default()
        };
        assert!(query().parse(empty()).unwrap().items.is_empty());
        assert_eq!(
            query().decode(SESSION, packet(vec![])),
            Err(Failure::Unconfirmed)
        );
        let second = Request::new(OWNER, APP, CONTEXT, Some(7)).unwrap();
        assert_eq!(second.parse(empty()), Err(Failure::Unconfirmed));
        for reply in [
            Reply {
                more: true,
                ..empty()
            },
            Reply {
                total: Some(1),
                ..empty()
            },
            Reply {
                missing: vec![asset(5)],
                ..empty()
            },
            Reply {
                descriptions: vec![desc()],
                ..empty()
            },
        ] {
            assert_eq!(query().parse(reply), Err(Failure::Unconfirmed));
        }
    }

    #[test]
    fn rejects_wrong_scope_missing_members_duplicates_and_broken_pagination() {
        for bad in [
            Asset {
                app: 440,
                ..asset(7)
            },
            Asset {
                context: 2,
                ..asset(7)
            },
            Asset {
                missing: true,
                ..asset(7)
            },
            Asset {
                amount: -1,
                ..asset(7)
            },
            Asset {
                instance: 2,
                ..asset(7)
            },
            asset(0),
        ] {
            assert_eq!(
                query().parse(Reply {
                    assets: vec![bad],
                    ..one()
                }),
                Err(Failure::Unconfirmed)
            );
        }
        for reply in [
            Reply {
                descriptions: vec![Description { app: 440, ..desc() }],
                ..one()
            },
            Reply {
                assets: vec![asset(7), asset(7)],
                total: Some(2),
                ..one()
            },
            Reply {
                assets: vec![asset(7), asset(8)],
                descriptions: vec![desc(), desc()],
                total: Some(2),
                ..one()
            },
            Reply {
                more: true,
                total: Some(2),
                ..one()
            },
            Reply {
                more: true,
                last: Some(8),
                total: Some(2),
                ..one()
            },
            Reply {
                total: Some(0),
                ..one()
            },
            Reply {
                total: Some(2),
                ..one()
            },
            Reply {
                assets: (1..=PAGE_SIZE + 1).map(|id| asset(id as u64)).collect(),
                total: None,
                ..one()
            },
        ] {
            assert_eq!(query().parse(reply), Err(Failure::Unconfirmed));
        }
        let second = Request::new(OWNER, APP, CONTEXT, Some(7)).unwrap();
        assert_eq!(
            second.parse(Reply {
                total: Some(2),
                ..one()
            }),
            Err(Failure::Unconfirmed)
        );
    }

    #[test]
    fn cm_status_identity_and_method_must_match() {
        let read = query();
        let ok = || packet(one().encode_to_vec());
        for (code, failure) in [
            (None, Failure::Unconfirmed),
            (Some(10), Failure::Busy),
            (Some(15), Failure::Rejected(15)),
            (Some(84), Failure::RateLimited),
        ] {
            let mut p = ok();
            p.header.eresult = code;
            assert_eq!(read.decode(SESSION, p), Err(failure));
        }
        assert_eq!(read.decode(SESSION + 1, ok()), Err(Failure::Disconnected));
        let mut p = ok();
        p.header.steamid = Some(OWNER + 1);
        assert_eq!(read.decode(SESSION, p), Err(Failure::Disconnected));
        let mut p = ok();
        p.header.target_job_name = Some("Other#1".into());
        assert_eq!(read.decode(SESSION, p), Err(Failure::Unconfirmed));
        let mut p = ok();
        p.header.jobid_target = None;
        assert_eq!(read.decode(SESSION, p), Err(Failure::Unconfirmed));
        assert_eq!(
            read.decode(SESSION, packet(vec![10, 128])),
            Err(Failure::Unconfirmed)
        );
        assert_eq!(
            read.decode(SESSION, packet(vec![0; MAX_REPLY + 1])),
            Err(Failure::Unconfirmed)
        );
    }

    #[tokio::test]
    async fn stale_handles_and_invalid_requests_never_submit() {
        let api = Econ {
            owner: OWNER,
            connection: Weak::new(),
            reads: Arc::new(Semaphore::new(1)),
        };
        assert!(api.same_session(&api.clone()));
        assert!(!api.same_session(&Econ {
            owner: OWNER + 1,
            ..api.clone()
        }));
        let mut login = ConnectionState {
            steamid: Some(OWNER),
            client_session_id: Some(SESSION),
            ..Default::default()
        };
        assert_eq!(query().session(&login), Ok(SESSION));
        login.steamid = Some(OWNER + 1);
        assert_eq!(query().session(&login), Err(Failure::Disconnected));
        login.steamid = Some(OWNER);
        login.close_reason = Some("closed".into());
        assert_eq!(query().session(&login), Err(Failure::Disconnected));
        for (app, context, cursor) in [(0, CONTEXT, None), (APP, 0, None), (APP, CONTEXT, Some(0))]
        {
            assert_eq!(
                api.page(OWNER, app, context, cursor).await,
                Err(Failure::Unconfirmed)
            );
        }
        let held = api.reads.try_acquire().unwrap();
        assert_eq!(
            api.page(OWNER + 1, APP, CONTEXT, None).await,
            Err(Failure::Disconnected)
        );
        assert_eq!(
            api.page(OWNER, APP, CONTEXT, None).await,
            Err(Failure::Busy)
        );
        drop(held);
        assert_eq!(
            api.page(OWNER, APP, CONTEXT, None).await,
            Err(Failure::Disconnected)
        );
    }
}
