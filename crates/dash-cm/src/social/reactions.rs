//! Direct Steam message reactions are sets of account IDs, not counters.
//! Only the two participants in the requested conversation are accepted.
use super::*;
use prost::{
    Message,
    bytes::Bytes,
    encoding::{self, DecodeContext, WireType},
};
use std::sync::OnceLock;
use steam_cm_protocol::protobuf::{
    CFriendMessagesMessageReactionNotification as Notice,
    CFriendMessagesUpdateMessageReactionRequest as Update,
    CFriendMessagesUpdateMessageReactionResponse as Updated, CMsgClientEmoticonList,
    CMsgClientGetEmoticonList,
    c_friend_messages_get_recent_messages_response::friend_message::MessageReaction,
};
use tokio::sync::{broadcast, watch};

pub type Stamp = (u32, u32);
pub type History = BTreeMap<Stamp, BTreeMap<Kind, Actors>>;
type Collection = Arc<[Kind]>;
type Reply<T> = oneshot::Sender<Result<T, SocialError>>;
const NOTIFY: &str = "FriendMessagesClient.MessageReaction#1";
pub const MAX_TYPES_PER_MESSAGE: usize = 32;
const MAX_ITEMS: usize = 4096;
const MAX_COLLECTION_BYTES: usize = 512 * 1024;
const MAX_HISTORY_BYTES: usize = 2 * 1024 * 1024;
const MAX_REACTION_BYTES: usize = 512;

// Bound repeated fields before prost allocates a Vec. A short packet can
// contain thousands of two-byte empty records.
fn check_entries(
    mut raw: &[u8],
    tags: &[u32],
    mut remaining: usize,
    mut check: impl FnMut(&[u8]) -> Option<()>,
) -> Option<()> {
    while !raw.is_empty() {
        let (tag, wire) = encoding::decode_key(&mut raw).ok()?;
        if !tags.contains(&tag) {
            encoding::skip_field(wire, tag, &mut raw, DecodeContext::default()).ok()?;
            continue;
        }
        if wire != WireType::LengthDelimited {
            return None;
        }
        remaining = remaining.checked_sub(1)?;
        let size = usize::try_from(encoding::decode_varint(&mut raw).ok()?).ok()?;
        let (item, tail) = raw.split_at_checked(size)?;
        check(item)?;
        raw = tail;
    }
    Some(())
}

pub(super) fn check_history(raw: &[u8], limit: usize) -> bool {
    raw.len() <= MAX_HISTORY_BYTES
        && check_entries(raw, &[1], limit, |message| {
            check_entries(message, &[5], MAX_TYPES_PER_MESSAGE * 2, |group| {
                (group.len() <= MAX_REACTION_BYTES).then_some(())
            })
        })
        .is_some()
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Kind {
    pub sticker: bool,
    pub name: String,
}

impl Kind {
    fn parse(ty: i32, name: String) -> Option<Self> {
        if !matches!(ty, 1 | 2)
            || name.trim_matches(':').trim().is_empty()
            || name.len() > 96
            || name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\' | '?' | '#'))
        {
            return None;
        }
        Some(Self {
            sticker: ty == 2,
            name,
        })
    }

    fn code(&self) -> i32 {
        if self.sticker { 2 } else { 1 }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Actors {
    pub mine: bool,
    pub theirs: bool,
}

impl Actors {
    pub fn count(self) -> usize {
        usize::from(self.mine) + usize::from(self.theirs)
    }

    fn parse(owner: u64, peer: u64, ids: &[u32]) -> Option<Self> {
        if ids.len() > 8 {
            return None;
        }
        let mut set = Self::default();
        for &id in ids {
            if id == owner as u32 {
                set.mine = true;
            } else if id == peer as u32 {
                set.theirs = true;
            } else {
                return None;
            }
        }
        Some(set)
    }
}

pub(super) fn history(owner: u64, peer: u64, rows: Vec<MessageReaction>) -> BTreeMap<Kind, Actors> {
    let mut groups = BTreeMap::<Kind, Actors>::new();
    for row in rows.into_iter().take(MAX_TYPES_PER_MESSAGE) {
        let Some(kind) = Kind::parse(
            row.reaction_type.unwrap_or(0),
            row.reaction.unwrap_or_default(),
        ) else {
            continue;
        };
        if let Some(actors) = Actors::parse(owner, peer, &row.reactors).filter(|a| a.count() > 0) {
            let item = groups.entry(kind).or_default();
            item.mine |= actors.mine;
            item.theirs |= actors.theirs;
        }
    }
    groups
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub owner: u64,
    pub peer: u64,
    pub stamp: Stamp,
    pub kind: Kind,
    pub mine: bool,
    pub add: bool,
}

impl Change {
    fn decode(owner: u64, event: Notice) -> Option<Self> {
        let peer = event
            .steamid_friend
            .filter(|id| is_person(*id) && *id != owner)?;
        let reactor = event.reactor?;
        // A reactor can be a full SteamID or an account number in this fixed64 field.
        let mine = if reactor == owner || reactor == owner as u32 as u64 {
            true
        } else if reactor == peer || reactor == peer as u32 as u64 {
            false
        } else {
            return None;
        };
        Some(Self {
            owner,
            peer,
            mine,
            stamp: (
                event.server_timestamp.filter(|&t| t != 0)?,
                event.ordinal.unwrap_or(0),
            ),
            kind: Kind::parse(event.reaction_type?, event.reaction?)?,
            add: event.is_add.unwrap_or(false),
        })
    }

    fn request(&self) -> Result<Update, SocialError> {
        if !self.mine
            || self.stamp.0 == 0
            || !is_person(self.peer)
            || self.peer == self.owner
            || Kind::parse(self.kind.code(), self.kind.name.clone()).is_none()
        {
            return Err(SocialError::Changed);
        }
        Ok(Update {
            steamid: Some(self.peer),
            server_timestamp: Some(self.stamp.0),
            ordinal: Some(self.stamp.1),
            reaction_type: Some(self.kind.code()),
            reaction: Some(self.kind.name.clone()),
            is_add: Some(self.add),
        })
    }

    fn confirm(&self, result: Updated) -> Result<Actors, SocialError> {
        Actors::parse(self.owner, self.peer, &result.reactors)
            .filter(|a| a.mine == self.add)
            .ok_or(SocialError::Unconfirmed)
    }
}

pub(super) struct Feed {
    live: broadcast::Sender<Change>,
    owned: watch::Sender<Option<(u64, Arc<Catalog>)>>,
}

// The CM event loop only checks the length and shares the original Bytes.
// The first interested picker decodes and sorts off the receive loop.
struct Catalog {
    raw: Option<Bytes>,
    decoded: OnceLock<Result<Collection, SocialError>>,
}

impl Catalog {
    fn new(raw: &Bytes) -> Self {
        Self {
            raw: (raw.len() <= MAX_COLLECTION_BYTES).then(|| raw.clone()),
            decoded: OnceLock::new(),
        }
    }

    fn usable(&self) -> bool {
        self.raw.is_some() && !matches!(self.decoded.get(), Some(Err(_)))
    }

    fn items(&self) -> Result<Collection, SocialError> {
        self.decoded
            .get_or_init(|| {
                let raw = self.raw.as_ref().ok_or(SocialError::Unconfirmed)?;
                check_entries(raw, &[1, 2, 3], MAX_ITEMS, |item| {
                    (item.len() <= MAX_REACTION_BYTES).then_some(())
                })
                .ok_or(SocialError::Unconfirmed)?;
                let list = CMsgClientEmoticonList::decode(raw.clone())
                    .map_err(|_| SocialError::Unconfirmed)?;
                Ok(collection(list))
            })
            .clone()
    }
}

impl std::fmt::Debug for Feed {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Reactions")
    }
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            live: broadcast::channel(256).0,
            owned: watch::channel(None).0,
        }
    }
}

impl Feed {
    pub(super) fn reset(&self) {
        self.owned.send_replace(None);
    }
}

fn collection(list: CMsgClientEmoticonList) -> Collection {
    let mut items = Vec::new();
    let mut add =
        |ty, name: Option<String>, count: Option<i32>, last: Option<u32>, uses: Option<u32>| {
            let Some(mut name) = name.filter(|_| count != Some(0)) else {
                return;
            };
            // Inventory items can include the surrounding chat shortcode delimiters.
            if ty == 1
                && let Some(code) = name.strip_prefix(':').and_then(|s| s.strip_suffix(':'))
            {
                name = code.to_owned();
            }
            if let Some(kind) = Kind::parse(ty, name) {
                items.push((
                    std::cmp::Reverse((last.unwrap_or(0), uses.unwrap_or(0))),
                    kind,
                ));
            }
        };
    let remaining = MAX_ITEMS.saturating_sub(list.emoticons.len());
    for e in list.emoticons.into_iter().take(MAX_ITEMS) {
        add(1, e.name, e.count, e.time_last_used, e.use_count);
    }
    for s in list.stickers.into_iter().take(remaining) {
        add(2, s.name, s.count, s.time_last_used, s.use_count);
    }
    items.sort_unstable();
    let mut seen = std::collections::BTreeSet::new();
    items
        .into_iter()
        .map(|(_, kind)| kind)
        .filter(|k| seen.insert(k.clone()))
        .collect()
}

impl Service {
    pub fn observe_reaction(&self, packet: &Packet) {
        let feed = &self.handle.reactions;
        let catalog = packet.emsg == EMsg::ClientEmoticonList.raw();
        if !catalog
            && (feed.live.receiver_count() == 0
                || ![
                    EMsg::ServiceMethod.raw(),
                    EMsg::ServiceMethodSendToClient.raw(),
                ]
                .contains(&packet.emsg)
                || packet.target_job_name() != Some(NOTIFY))
        {
            return;
        }
        let Some(owner) = self
            .handle
            .roster
            .read()
            .ok()
            .and_then(|r| r.owner)
            .filter(|&id| is_person(id))
        else {
            return;
        };
        if catalog {
            feed.owned
                .send_replace(Some((owner, Arc::new(Catalog::new(&packet.body)))));
        } else if packet.body.len() <= MAX_REACTION_BYTES
            && let Ok(raw) = packet.decode_body::<Notice>()
            && let Some(change) = Change::decode(owner, raw)
            && self.handle.accepts_chat(owner, Some(change.peer))
        {
            let _ = feed.live.send(change);
        }
    }
}

pub(crate) enum Request {
    Update(Change, Reply<Actors>),
    Collection(u64, u64, Reply<Collection>),
}

impl std::fmt::Debug for Request {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("ReactionRequest")
    }
}

impl Social {
    pub fn reaction_events(&self) -> broadcast::Receiver<Change> {
        self.reactions.live.subscribe()
    }

    pub async fn update_reaction(&self, change: Change) -> Result<Actors, SocialError> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .try_send(Work::Reactions(Request::Update(change, tx)))
            .map_err(|_| SocialError::Unconfirmed)?;
        rx.await.unwrap_or(Err(SocialError::Unconfirmed))
    }

    pub async fn reaction_collection(
        &self,
        owner: u64,
        peer: u64,
    ) -> Result<Collection, SocialError> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .try_send(Work::Reactions(Request::Collection(owner, peer, tx)))
            .map_err(|_| SocialError::Unconfirmed)?;
        rx.await.unwrap_or(Err(SocialError::Unconfirmed))
    }
}

impl Request {
    pub(super) async fn run(self, connection: &Mutex<Connection>, social: &Social) {
        let rpc = messages::Rpc { connection, social };
        match self {
            Self::Update(change, reply) => {
                let result = async {
                    let request = change.request()?;
                    let packet = rpc
                        .call(
                            change.owner,
                            Some(change.peer),
                            &reply,
                            "FriendMessages.UpdateMessageReaction#1",
                            &request,
                        )
                        .await?;
                    if packet.body.len() > MAX_REACTION_BYTES {
                        return Err(SocialError::Unconfirmed);
                    }
                    packet
                        .decode_body::<Updated>()
                        .map_err(|_| SocialError::Unconfirmed)
                        .and_then(|data| change.confirm(data))
                }
                .await;
                let _ = reply.send(result);
            }
            Self::Collection(owner, peer, reply) => {
                let result = timeout(WAIT, async {
                    // This EMsg replies by push rather than job ID. Subscribe first.
                    let mut catalog = social.reactions.owned.subscribe();
                    {
                        let connection = connection.lock().await;
                        let state = connection.state_snapshot().await;
                        if reply.is_closed()
                            || state.steamid != Some(owner)
                            || !social.accepts_chat(owner, Some(peer))
                        {
                            return Err(SocialError::Changed);
                        }
                        if let Some((id, items)) = &*catalog.borrow_and_update()
                            && *id == owner
                            && items.usable()
                        {
                            return Ok(items.clone());
                        }
                        let header = CMsgProtoBufHeader {
                            steamid: Some(owner),
                            client_sessionid: state.client_session_id,
                            ..Default::default()
                        };
                        connection
                            .send_message(
                                EMsg::ClientGetEmoticonList,
                                &header,
                                &CMsgClientGetEmoticonList {},
                            )
                            .await
                            .map_err(|_| SocialError::Unconfirmed)?;
                    }
                    catalog.changed().await.map_err(|_| SocialError::Changed)?;
                    catalog
                        .borrow()
                        .as_ref()
                        .filter(|(id, _)| *id == owner && social.accepts_chat(owner, Some(peer)))
                        .map(|(_, items)| items.clone())
                        .ok_or(SocialError::Changed)
                })
                .await
                .unwrap_or(Err(SocialError::Unconfirmed));
                let result = match result {
                    Ok(catalog) if !reply.is_closed() => {
                        let items = tokio::task::spawn_blocking(move || catalog.items())
                            .await
                            .unwrap_or(Err(SocialError::Unconfirmed));
                        if social.accepts_chat(owner, Some(peer)) {
                            items
                        } else {
                            Err(SocialError::Changed)
                        }
                    }
                    Ok(_) => return,
                    Err(err) => Err(err),
                };
                let _ = reply.send(result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;
    use steam_cm_protocol::protobuf::c_msg_client_emoticon_list::{Emoticon, Sticker};

    const OWNER: u64 = 0x0110_0001_0000_0001;
    const PEER: u64 = OWNER + 1;

    #[test]
    fn catalog_bytes_and_record_counts_are_capped_before_decoding() {
        for bytes in [
            Bytes::from(vec![0u8; MAX_COLLECTION_BYTES + 1]),
            Bytes::from([0x0au8, 0].repeat(MAX_ITEMS + 1)),
            Bytes::from([0x12u8, 0].repeat(MAX_ITEMS + 1)),
            Bytes::from_static(&[0x0a, 0xff, 0x7f]),
        ] {
            let catalog = Catalog::new(&bytes);
            if bytes.len() > MAX_COLLECTION_BYTES {
                assert!(catalog.raw.is_none());
            }
            assert!(catalog.decoded.get().is_none());
            assert_eq!(catalog.items(), Err(SocialError::Unconfirmed));
            assert!(!catalog.usable());
        }
        let entry = Emoticon {
            name: Some("a".repeat(513)),
            ..Default::default()
        };
        let raw = CMsgClientEmoticonList {
            emoticons: vec![entry],
            ..Default::default()
        }
        .encode_to_vec();
        assert!(Catalog::new(&raw.into()).items().is_err());
    }

    #[test]
    fn history_limits_apply_before_and_after_protobuf_decoding() {
        use steam_cm_protocol::protobuf::{
            CFriendMessagesGetRecentMessagesResponse as Page,
            c_friend_messages_get_recent_messages_response::FriendMessage,
        };
        let rows: Vec<_> = (0..MAX_TYPES_PER_MESSAGE * 2 + 1)
            .map(|i| MessageReaction {
                reaction_type: Some(1),
                reaction: Some(format!("k{i}")),
                reactors: vec![1],
            })
            .collect();
        let mut page = Page {
            messages: vec![FriendMessage {
                reactions: rows.clone(),
                ..Default::default()
            }],
            more_available: Some(true),
        };
        assert!(!check_history(&page.encode_to_vec(), 50));
        page.messages[0].reactions.pop();
        assert!(check_history(&page.encode_to_vec(), 50));
        assert!(!check_history(&page.encode_to_vec(), 0));
        assert!(!check_history(&vec![0; MAX_HISTORY_BYTES + 1], 50));
        assert_eq!(history(OWNER, PEER, rows).len(), MAX_TYPES_PER_MESSAGE);
        assert!(Actors::parse(OWNER, PEER, &[1; 9]).is_none());
    }

    fn notice() -> Notice {
        Notice {
            steamid_friend: Some(PEER),
            server_timestamp: Some(123),
            ordinal: Some(7),
            reactor: Some(OWNER),
            reaction_type: Some(1),
            reaction: Some("emote".into()),
            is_add: Some(true),
        }
    }

    #[test]
    fn history_groups_only_the_two_participants_and_distinguishes_stickers() {
        let row = |ty, ids| MessageReaction {
            reaction_type: Some(ty),
            reaction: Some("good".into()),
            reactors: ids,
        };
        let map = history(
            OWNER,
            PEER,
            vec![
                row(1, vec![1, 1]),
                row(1, vec![2]),
                row(2, vec![1]),
                row(2, vec![2, 99]),
                row(3, vec![1]),
            ],
        );
        assert_eq!(map.len(), 2);
        assert_eq!(map[&Kind::parse(1, "good".into()).unwrap()].count(), 2);
        assert_eq!(map[&Kind::parse(2, "good".into()).unwrap()].count(), 1);
        assert!(Kind::parse(1, "../good".into()).is_none());
    }

    #[test]
    fn update_matches_stamp_partner_and_explicit_reactors() {
        let mut change = Change::decode(OWNER, notice()).unwrap();
        let wire = change.request().unwrap();
        assert_eq!(
            (wire.steamid, wire.server_timestamp, wire.ordinal),
            (Some(PEER), Some(123), Some(7))
        );
        assert_eq!(
            (wire.reaction_type, wire.reaction.as_deref(), wire.is_add),
            (Some(1), Some("emote"), Some(true))
        );
        assert!(change.confirm(Updated { reactors: vec![2] }).is_err());
        assert!(
            change
                .confirm(Updated {
                    reactors: vec![1, 3]
                })
                .is_err()
        );
        assert_eq!(
            change
                .confirm(Updated {
                    reactors: vec![1, 2, 2]
                })
                .unwrap()
                .count(),
            2
        );
        change.add = false;
        assert_eq!(change.request().unwrap().is_add, Some(false));
        assert_eq!(change.confirm(Updated::default()).unwrap().count(), 0);
        change.mine = false;
        assert!(change.request().is_err());
    }

    #[test]
    fn push_requires_message_service_current_owner_and_friend() {
        let svc = Service::default();
        svc.set_owner(Some(OWNER));
        let mut events = svc.handle.reaction_events();
        let mut packet = Packet {
            emsg: EMsg::ServiceMethod.raw(),
            header: CMsgProtoBufHeader {
                target_job_name: Some(NOTIFY.into()),
                ..Default::default()
            },
            body: notice().encode_to_vec().into(),
        };
        svc.observe_reaction(&packet);
        assert!(events.try_recv().is_err());
        {
            let mut r = svc.handle.roster.write().unwrap();
            r.ready = true;
            r.people.insert(PEER, (Relation::Friend, String::new()));
        }
        svc.observe_reaction(&packet);
        assert_eq!(events.try_recv().ok(), Change::decode(OWNER, notice()));
        packet.header.target_job_name = Some("FriendMessagesClient.IncomingMessage#1".into());
        svc.observe_reaction(&packet);
        packet.header.target_job_name = Some(NOTIFY.into());
        packet.body = Notice {
            reactor: Some(OWNER + 9),
            ..notice()
        }
        .encode_to_vec()
        .into();
        svc.observe_reaction(&packet);
        assert!(events.try_recv().is_err());
        packet.body = Notice {
            reactor: Some(2),
            is_add: Some(false),
            ..notice()
        }
        .encode_to_vec()
        .into();
        svc.observe_reaction(&packet);
        let change = events.try_recv().unwrap();
        assert!(!change.mine && !change.add);
    }

    #[test]
    fn owned_items_follow_usage_and_are_discarded_on_identity_change() {
        let svc = Service::default();
        svc.set_owner(Some(OWNER));
        let item = Emoticon {
            name: Some(":emote:".into()),
            count: Some(1),
            ..Default::default()
        };
        let list = CMsgClientEmoticonList {
            emoticons: vec![
                item.clone(),
                item,
                Emoticon {
                    name: Some(":gone:".into()),
                    count: Some(0),
                    ..Default::default()
                },
            ],
            stickers: vec![Sticker {
                name: Some("star".into()),
                time_last_used: Some(100),
                ..Default::default()
            }],
            ..Default::default()
        };
        svc.observe_reaction(&Packet {
            emsg: EMsg::ClientEmoticonList.raw(),
            header: Default::default(),
            body: list.encode_to_vec().into(),
        });
        let (owner, catalog) = svc.handle.reactions.owned.borrow().clone().unwrap();
        assert!(catalog.decoded.get().is_none());
        let kinds = catalog.items().unwrap();
        assert_eq!(owner, OWNER);
        assert_eq!(kinds.len(), 2);
        assert!(kinds[0].sticker);
        assert_eq!(kinds[1].name, "emote");
        svc.set_owner(Some(PEER));
        assert!(svc.handle.reactions.owned.borrow().is_none());
    }
}
