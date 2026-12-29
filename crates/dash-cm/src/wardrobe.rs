//! Owned profile decorations on the current Steam CM connection. A snapshot is
//! immutable and usable for writes only in the login that returned it.
use crate::{is_person, Connection, EMsg, Social};
use prost::Message;
use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, OnceLock, Weak,
    },
    time::{Duration, Instant},
};
use steam_cm_protocol::{
    connection::ConnectionState, message::Packet, protobuf::CMsgProtoBufHeader,
};
use tokio::{
    sync::{oneshot, Mutex},
    time::timeout,
};

const LANGUAGE: &str = "russian";
const WAIT: Duration = Duration::from_secs(8);
const MAX_REPLY: usize = 8 * 1024 * 1024;
const MAX_ITEMS: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Frame,
    Avatar,
    Background,
    MiniProfile,
}

impl Slot {
    const ALL: [Self; 4] = [
        Self::Background,
        Self::MiniProfile,
        Self::Frame,
        Self::Avatar,
    ];

    pub fn is_background(self) -> bool {
        matches!(self, Self::Background | Self::MiniProfile)
    }

    fn class(self) -> u32 {
        match self {
            Self::Frame => 14,
            Self::Avatar => 15,
            Self::Background => 3,
            Self::MiniProfile => 13,
        }
    }

    fn setter(self) -> &'static str {
        match self {
            Self::Frame => "Player.SetAvatarFrame#1",
            Self::Avatar => "Player.SetAnimatedAvatar#1",
            Self::Background => "Player.SetProfileBackground#1",
            Self::MiniProfile => "Player.SetMiniProfileBackground#1",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: u64,
    pub slot: Slot,
    pub name: String,
    pub art: Artwork,
}

/// Validated Steam community paths shared by the public profile and owned items.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Artwork {
    pub poster: Option<String>,
    pub animation: Option<String>,
    pub movies: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Busy,
    Unavailable,
    Stale,
    Rejected(i32),
    Unconfirmed,
}

type Result<T> = std::result::Result<T, Error>;
type Equipped = [Option<u64>; Slot::ALL.len()];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Login {
    owner: u64,
    generation: u64,
    session_id: i32,
}

#[derive(Default, Debug)]
pub(crate) struct Gate {
    account: OnceLock<(u64, u64)>,
    revision: AtomicU64,
    active: Mutex<()>,
}

#[derive(Clone, Debug)]
pub struct Wardrobe {
    gate: Weak<Gate>,
    login: Login,
    revision: u64,
    items: Arc<[Item]>,
    equipped: Equipped,
}

impl Wardrobe {
    pub fn owner(&self) -> u64 {
        self.login.owner
    }
    pub fn generation(&self) -> u64 {
        self.login.generation
    }
    pub fn items(&self) -> &[Item] {
        &self.items
    }
    pub fn equipped(&self, slot: Slot) -> Option<u64> {
        self.equipped[slot as usize]
    }

    pub fn matches(&self, api: &Social, owner: u64, generation: u64) -> bool {
        self.owner() == owner
            && self.generation() == generation
            && api.wardrobe_owner(owner)
            && self.current(&api.wardrobe)
    }

    fn current(&self, gate: &Arc<Gate>) -> bool {
        self.gate.ptr_eq(&Arc::downgrade(gate))
            && gate.account.get() == Some(&(self.owner(), self.generation()))
            && gate.revision.load(Ordering::Acquire) == self.revision
    }
}

#[derive(Clone, Debug)]
struct Choice {
    source: Wardrobe,
    slot: Slot,
    target: Option<u64>,
}

impl Choice {
    fn permitted(&self, rows: &[Item], equipped: Equipped) -> bool {
        let current = equipped[self.slot as usize];
        if current != self.source.equipped(self.slot) || current == self.target {
            return false;
        }
        match self.target {
            None => current.is_some(),
            Some(id) => {
                id != 0
                    && rows
                        .iter()
                        .any(|item| item.slot == self.slot && item.id == id)
            }
        }
    }
}

impl Social {
    /// Called by the account manager when it accepts the authenticated login.
    /// A later request, including a read, cannot switch this handle's owner.
    pub fn bind_wardrobe(&self, owner: u64, generation: u64) {
        if is_person(owner) && generation != 0 {
            let _ = self.wardrobe.account.set((owner, generation));
        }
    }

    pub async fn wardrobe(&self, owner: u64, generation: u64) -> Result<Wardrobe> {
        self.profile_request(owner, generation, None).await
    }

    /// Call only after the user has reviewed the item and confirmed the change.
    pub async fn equip(
        &self,
        owner: u64,
        generation: u64,
        source: &Wardrobe,
        slot: Slot,
        id: u64,
    ) -> Result<Wardrobe> {
        self.change_item(owner, generation, source, slot, Some(id))
            .await
    }

    /// Only remove the item displayed when the user confirmed this slot.
    pub async fn unequip(
        &self,
        owner: u64,
        generation: u64,
        source: &Wardrobe,
        slot: Slot,
    ) -> Result<Wardrobe> {
        self.change_item(owner, generation, source, slot, None)
            .await
    }

    async fn change_item(
        &self,
        owner: u64,
        generation: u64,
        source: &Wardrobe,
        slot: Slot,
        target: Option<u64>,
    ) -> Result<Wardrobe> {
        let choice = Choice {
            source: source.clone(),
            slot,
            target,
        };
        if !source.matches(self, owner, generation)
            || !choice.permitted(source.items(), source.equipped)
        {
            return Err(Error::Stale);
        }
        self.profile_request(owner, generation, Some(choice)).await
    }

    async fn profile_request(
        &self,
        owner: u64,
        generation: u64,
        choice: Option<Choice>,
    ) -> Result<Wardrobe> {
        if self.wardrobe.account.get() != Some(&(owner, generation)) {
            return Err(Error::Stale);
        }
        let (reply, result) = oneshot::channel();
        self.queue_wardrobe(Request {
            owner,
            generation,
            choice,
            queued: Instant::now(),
            reply,
        })?;
        result.await.unwrap_or(Err(Error::Unconfirmed))
    }
}

#[derive(Debug)]
pub(crate) struct Request {
    owner: u64,
    generation: u64,
    choice: Option<Choice>,
    queued: Instant,
    reply: oneshot::Sender<Result<Wardrobe>>,
}

impl Request {
    pub async fn run(self, connection: &Mutex<Connection>, api: &Social) {
        let result = self.execute(connection, api).await;
        let _ = self.reply.send(result);
    }

    async fn execute(&self, connection: &Mutex<Connection>, api: &Social) -> Result<Wardrobe> {
        let gate = &api.wardrobe;
        let _active = gate.active.try_lock().map_err(|_| Error::Busy)?;
        if self.queued.elapsed() >= WAIT
            || self.reply.is_closed()
            || !api.wardrobe_owner(self.owner)
        {
            return Err(Error::Unavailable);
        }
        let state = timeout(WAIT, async {
            connection.lock().await.state_snapshot().await
        })
        .await
        .map_err(|_| Error::Unavailable)?;
        let login = Login::verified(&state, self.owner, self.generation)?;
        if gate.account.get() != Some(&(login.owner, login.generation)) {
            return Err(Error::Stale);
        }
        let rpc = Rpc {
            connection,
            api,
            login,
            reply: &self.reply,
        };
        sync(&rpc, gate, login, self.choice.as_ref()).await
    }
}

impl Login {
    fn verified(state: &ConnectionState, owner: u64, generation: u64) -> Result<Self> {
        if !is_person(owner)
            || generation == 0
            || state.steamid != Some(owner)
            || state.close_reason.is_some()
        {
            return Err(Error::Stale);
        }
        Ok(Self {
            owner,
            generation,
            session_id: state.client_session_id.ok_or(Error::Unavailable)?,
        })
    }
}

struct Rpc<'a> {
    connection: &'a Mutex<Connection>,
    api: &'a Social,
    login: Login,
    reply: &'a oneshot::Sender<Result<Wardrobe>>,
}

impl Rpc<'_> {
    async fn call<T: Message + Default>(
        &self,
        name: &'static str,
        request: &impl Message,
    ) -> Result<T> {
        timeout(WAIT, async {
            let rx = {
                let conn = self.connection.lock().await;
                let state = conn.state_snapshot().await;
                let login = Login::verified(&state, self.login.owner, self.login.generation)?;
                if self.reply.is_closed()
                    || !self.api.wardrobe_owner(login.owner)
                    || self.login != login
                {
                    return Err(Error::Stale);
                }
                let header = CMsgProtoBufHeader {
                    steamid: Some(login.owner),
                    client_sessionid: Some(login.session_id),
                    target_job_name: Some(name.into()),
                    ..Default::default()
                };
                conn.send_request(EMsg::ServiceMethodCallFromClient, header, request)
                    .await
                    .map_err(|_| Error::Unavailable)?
            };
            // Let presence and chat use the connection while waiting for the job.
            let packet = rx
                .await
                .ok()
                .and_then(std::result::Result::ok)
                .ok_or(Error::Unavailable)?;
            if !self.api.wardrobe_owner(self.login.owner) {
                return Err(Error::Stale);
            }
            decode(packet, self.login)
        })
        .await
        .map_err(|_| Error::Unavailable)?
    }
}

fn decode<T: Message + Default>(packet: Packet, login: Login) -> Result<T> {
    if packet.emsg != EMsg::ServiceMethodResponse.raw()
        || packet.body.len() > MAX_REPLY
        || packet.header.steamid.is_some_and(|id| id != login.owner)
        || packet
            .header
            .client_sessionid
            .is_some_and(|id| id != login.session_id)
    {
        return Err(Error::Unavailable);
    }
    match packet.header.eresult {
        Some(1) => packet.decode_body::<T>().map_err(|_| Error::Unavailable),
        Some(code) => Err(Error::Rejected(code)),
        None => Err(Error::Unavailable),
    }
}

trait Player {
    async fn owned(&self) -> Result<Vec<Item>>;
    async fn equipped(&self, items: &mut [Item]) -> Result<Equipped>;
    async fn set(&self, slot: Slot, id: Option<u64>) -> Result<()>;
}

impl Player for Rpc<'_> {
    async fn owned(&self) -> Result<Vec<Item>> {
        let request = GetOwned {
            language: LANGUAGE.into(),
            filters: Slot::ALL.map(Slot::class).to_vec(),
        };
        let data: OwnedItems = self.call("Player.GetProfileItemsOwned#1", &request).await?;
        data.items()
    }

    async fn equipped(&self, items: &mut [Item]) -> Result<Equipped> {
        let request = GetEquipped {
            steamid: self.login.owner,
            language: LANGUAGE.into(),
        };
        let data: EquippedItems = self
            .call("Player.GetProfileItemsEquipped#1", &request)
            .await?;
        data.ids(items)
    }

    async fn set(&self, slot: Slot, id: Option<u64>) -> Result<()> {
        self.call::<Empty>(slot.setter(), &SetItem { id })
            .await
            .map(|_| ())
    }
}

async fn sync(
    player: &impl Player,
    gate: &Arc<Gate>,
    login: Login,
    choice: Option<&Choice>,
) -> Result<Wardrobe> {
    if let Some(c) = choice {
        if c.source.login != login
            || !c.source.current(gate)
            || !c.permitted(c.source.items(), c.source.equipped)
        {
            return Err(Error::Stale);
        }
    }
    // The item may have been traded away or the slot changed in Steam after
    // opening the popup. Re-check both before the sole write.
    let mut items = player.owned().await?;
    let mut equipped = player.equipped(&mut items).await?;
    let revision = gate.revision.fetch_add(1, Ordering::AcqRel) + 1;
    if let Some(c) = choice {
        if !c.permitted(&items, equipped) {
            return Err(Error::Stale);
        }
        player
            .set(c.slot, c.target)
            .await
            .map_err(|error| match error {
                Error::Rejected(_) => error,
                _ => Error::Unconfirmed,
            })?;
        equipped = player
            .equipped(&mut items)
            .await
            .map_err(|_| Error::Unconfirmed)?;
        if equipped[c.slot as usize] != c.target {
            return Err(Error::Unconfirmed);
        }
    }
    Ok(Wardrobe {
        gate: Arc::downgrade(gate),
        login,
        revision,
        items: items.into(),
        equipped,
    })
}

// steammessages_player.steamclient.proto. Community item IDs are varints,
// while the SteamID is fixed64.
#[derive(Clone, Message)]
struct GetOwned {
    #[prost(string, required, tag = "1")]
    language: String,
    #[prost(uint32, repeated, packed = "false", tag = "2")]
    filters: Vec<u32>,
}
#[derive(Clone, Message)]
struct GetEquipped {
    #[prost(fixed64, required, tag = "1")]
    steamid: u64,
    #[prost(string, required, tag = "2")]
    language: String,
}
#[derive(Clone, Message)]
struct SetItem {
    // Steam Community's profile editor leaves communityitemid unset for
    // the default appearance. A zero inventory ID is never a valid choice.
    #[prost(uint64, optional, tag = "1")]
    id: Option<u64>,
}
#[derive(Clone, Message)]
struct Empty {}
#[derive(Clone, Message)]
struct ProfileItem {
    #[prost(uint64, tag = "1")]
    id: u64,
    #[prost(string, tag = "2")]
    small: String,
    #[prost(string, tag = "3")]
    large: String,
    #[prost(string, tag = "4")]
    name: String,
    #[prost(string, tag = "5")]
    title: String,
    #[prost(uint32, optional, tag = "9")]
    class: Option<u32>,
    #[prost(string, tag = "10")]
    webm: String,
    #[prost(string, tag = "11")]
    mp4: String,
    #[prost(string, tag = "13")]
    webm_small: String,
    #[prost(string, tag = "14")]
    mp4_small: String,
}
#[derive(Clone, Message)]
struct OwnedItems {
    #[prost(message, repeated, tag = "1")]
    backgrounds: Vec<ProfileItem>,
    #[prost(message, repeated, tag = "2")]
    mini_backgrounds: Vec<ProfileItem>,
    #[prost(message, repeated, tag = "3")]
    frames: Vec<ProfileItem>,
    #[prost(message, repeated, tag = "4")]
    avatars: Vec<ProfileItem>,
}
#[derive(Clone, Message)]
struct EquippedItems {
    #[prost(message, optional, tag = "1")]
    background: Option<ProfileItem>,
    #[prost(message, optional, tag = "2")]
    mini_background: Option<ProfileItem>,
    #[prost(message, optional, tag = "3")]
    frame: Option<ProfileItem>,
    #[prost(message, optional, tag = "4")]
    avatar: Option<ProfileItem>,
}

fn asset(path: &str, formats: &[&str]) -> Option<String> {
    let (app, file) = path.strip_prefix("items/")?.split_once('/')?;
    let (name, ext) = file.rsplit_once('.')?;
    if app.len() > 10
        || !app.bytes().all(|b| b.is_ascii_digit())
        || app.parse::<u32>().ok()? == 0
        || name.is_empty()
        || name.len() > 180
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || !formats
            .iter()
            .any(|allowed| ext.eq_ignore_ascii_case(allowed))
    {
        return None;
    }
    Some(format!(
        "https://shared.fastly.steamstatic.com/community_assets/images/{path}"
    ))
}

pub fn image(path: &str) -> Option<String> {
    asset(path, &["png", "webp", "jpg", "jpeg", "gif"])
}

impl Artwork {
    const ANIMATED: [&'static str; 3] = ["gif", "webp", "png"];

    pub fn from_paths(
        slot: Slot,
        small: &str,
        large: &str,
        mp4: [&str; 2],
        webm: [&str; 2],
    ) -> Self {
        let mut movies = Vec::new();
        if slot != Slot::Frame {
            for (paths, ext) in [(mp4, "mp4"), (webm, "webm")] {
                for url in paths.into_iter().filter_map(|path| asset(path, &[ext])) {
                    if !movies.contains(&url) {
                        movies.push(url);
                    }
                }
            }
        }
        // Steam's frame pair is typically an APNG in image_small and a
        // one-frame PNG in image_large. An avatar GIF may be in either field.
        let paths = if slot.is_background() {
            [large, small]
        } else {
            [small, large]
        };
        let animation = Self::ANIMATED
            .into_iter()
            .find_map(|ext| paths.into_iter().find_map(|path| asset(path, &[ext])));
        let poster = paths
            .into_iter()
            .filter_map(image)
            .find(|url| Some(url) != animation.as_ref())
            .or_else(|| animation.clone());
        Self {
            poster,
            animation,
            movies,
        }
    }

    fn supplement(&mut self, equipped: Self) {
        self.poster = self.poster.take().or(equipped.poster);
        self.animation = self
            .animation
            .take()
            .into_iter()
            .chain(equipped.animation)
            .min_by_key(|url| {
                let ext = url.rsplit('.').next().unwrap_or_default();
                Self::ANIMATED
                    .iter()
                    .position(|&e| ext.eq_ignore_ascii_case(e))
            });
        if self.movies.is_empty() {
            self.movies = equipped.movies;
        }
    }
}

impl ProfileItem {
    fn artwork(&self, slot: Slot) -> Artwork {
        Artwork::from_paths(
            slot,
            &self.small,
            &self.large,
            [&self.mp4_small, &self.mp4],
            [&self.webm_small, &self.webm],
        )
    }

    fn valid(&self, slot: Slot) -> bool {
        self.id != 0 && self.class.is_none_or(|class| class == slot.class())
    }

    fn display_name(&self) -> String {
        for value in [&self.title, &self.name] {
            let name: String = value.trim().chars().filter(|c| !c.is_control() &&
                !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
                .take(120).collect();
            if !name.is_empty() && !name.starts_with('#') {
                return name;
            }
        }
        format!("Предмет {}", self.id)
    }
}

impl OwnedItems {
    fn items(self) -> Result<Vec<Item>> {
        if self.backgrounds.len()
            + self.mini_backgrounds.len()
            + self.frames.len()
            + self.avatars.len()
            > MAX_ITEMS
        {
            return Err(Error::Unavailable);
        }
        let mut rows = vec![];
        let mut seen = HashSet::new();
        for (slot, items) in [
            (Slot::Frame, self.frames),
            (Slot::Avatar, self.avatars),
            (Slot::Background, self.backgrounds),
            (Slot::MiniProfile, self.mini_backgrounds),
        ] {
            for item in items {
                if !item.valid(slot) {
                    continue;
                }
                if !seen.insert(item.id) {
                    return Err(Error::Unavailable);
                }
                rows.push(Item {
                    id: item.id,
                    slot,
                    name: item.display_name(),
                    art: item.artwork(slot),
                });
            }
        }
        Ok(rows)
    }
}

impl EquippedItems {
    fn ids(self, owned: &mut [Item]) -> Result<Equipped> {
        let mut ids = Equipped::default();
        for (slot, item) in [
            (Slot::Frame, self.frame),
            (Slot::Avatar, self.avatar),
            (Slot::Background, self.background),
            (Slot::MiniProfile, self.mini_background),
        ] {
            if let Some(item) = item {
                if !item.valid(slot) {
                    return Err(Error::Unavailable);
                }
                ids[slot as usize] = Some(item.id);
                // Equipped replies can include motion assets missing in the
                // inventory. They never introduce a new selectable item.
                if let Some(row) = owned.iter_mut().find(|r| r.slot == slot && r.id == item.id) {
                    row.art.supplement(item.artwork(slot));
                }
            }
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const LOGIN: Login = Login {
        owner: 0x0110_0001_0000_002a,
        generation: 7,
        session_id: 29,
    };

    #[test]
    fn player_messages_use_the_service_field_numbers_and_id_encodings() {
        let owned = GetOwned {
            language: LANGUAGE.into(),
            filters: Slot::ALL.map(Slot::class).to_vec(),
        };
        assert_eq!(
            owned.encode_to_vec().as_slice(),
            b"\x0a\x07russian\x10\x03\x10\x0d\x10\x0e\x10\x0f"
        );
        let equipped = GetEquipped {
            steamid: LOGIN.owner,
            language: LANGUAGE.into(),
        };
        assert_eq!(
            equipped.encode_to_vec().as_slice(),
            b"\x09\x2a\x00\x00\x00\x01\x00\x10\x01\x12\x07russian"
        );
        assert_eq!(SetItem { id: Some(450) }.encode_to_vec(), [8, 194, 3]);
        assert!(SetItem { id: None }.encode_to_vec().is_empty());
        assert_eq!(Slot::Frame.setter(), "Player.SetAvatarFrame#1");
        assert_eq!(Slot::Avatar.setter(), "Player.SetAnimatedAvatar#1");
        assert_eq!(Slot::Background.setter(), "Player.SetProfileBackground#1");
        assert_eq!(
            Slot::MiniProfile.setter(),
            "Player.SetMiniProfileBackground#1"
        );
        let bytes = [
            10, 4, 8, 11, 72, 3, 18, 4, 8, 44, 72, 13, 26, 4, 8, 22, 72, 14, 34, 4, 8, 33, 72, 15,
        ];
        let items = OwnedItems::decode(bytes.as_slice())
            .unwrap()
            .items()
            .unwrap();
        let ids = EquippedItems::decode(bytes.as_slice())
            .unwrap()
            .ids(&mut [])
            .unwrap();
        assert_eq!(ids, [Some(22), Some(33), Some(11), Some(44)]);
        assert_eq!(items.len(), Slot::ALL.len());
        for item in items {
            assert_eq!(Some(item.id), ids[item.slot as usize]);
        }
    }

    #[test]
    fn motion_tags_are_exact_and_equipped_media_cannot_expand_the_inventory() {
        let mut bytes = vec![8, 24, 72, 13];
        for (tag, name) in [
            (82, "bg.webm"),
            (90, "bg.mp4"),
            (106, "sm.webm"),
            (114, "sm.mp4"),
        ] {
            let path = format!("items/7/{name}");
            bytes.extend([tag, path.len() as u8]);
            bytes.extend(path.as_bytes());
        }
        let mini = ProfileItem::decode(bytes.as_slice()).unwrap();
        let mut items = OwnedItems {
            mini_backgrounds: vec![ProfileItem {
                id: 24,
                large: "items/7/card.jpg".into(),
                ..Default::default()
            }],
            avatars: vec![ProfileItem {
                id: 25,
                small: "items/7/photo.png".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
        .items()
        .unwrap();
        let avatar = ProfileItem {
            id: 25,
            large: "items/7/full.gif".into(),
            ..Default::default()
        };
        let other = ProfileItem {
            id: 30,
            mp4: "items/7/other.mp4".into(),
            ..Default::default()
        };
        EquippedItems {
            mini_background: Some(mini),
            avatar: Some(avatar),
            background: Some(other),
            ..Default::default()
        }
        .ids(&mut items)
        .unwrap();
        assert_eq!(items.len(), 2);
        let mini = &items.iter().find(|i| i.id == 24).unwrap().art;
        assert!(mini.poster.as_deref().unwrap().ends_with("/card.jpg"));
        let files = mini
            .movies
            .iter()
            .map(|u| u.rsplit('/').next().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(files, ["sm.mp4", "bg.mp4", "sm.webm", "bg.webm"]);
        let face = &items.iter().find(|i| i.id == 25).unwrap().art;
        assert!(face.poster.as_deref().unwrap().ends_with("/photo.png"));
        assert!(face.animation.as_deref().unwrap().ends_with("/full.gif"));
    }

    #[test]
    fn equipped_portraits_prefer_the_steam_animation_over_the_matching_still() {
        for (slot, moving, still) in [
            (Slot::Frame, "items/7/loop.png", "items/7/frame.png"),
            (Slot::Avatar, "items/7/loop.GIF", "items/7/avatar.jpg"),
        ] {
            let art = Artwork::from_paths(slot, moving, still, [""; 2], [""; 2]);
            assert!(art.animation.unwrap().ends_with(moving));
            assert!(art.poster.unwrap().ends_with(still));
        }
    }

    #[test]
    fn profile_media_uses_only_relative_steam_assets_and_valid_video_extensions() {
        let valid = "items/8/ok.mp4";
        let art = Artwork::from_paths(
            Slot::Background,
            "",
            "",
            [valid; 2],
            ["items/8/../ok.webm", "https://x.invalid/a.webm"],
        );
        assert_eq!(
            art.movies,
            ["https://shared.fastly.steamstatic.com/community_assets/images/items/8/ok.mp4"]
        );
        let invalid = Artwork::from_paths(
            Slot::Avatar,
            "items/2/p.svg",
            "items/2/p.exe",
            ["items/2/a.mp4?data", "items/2/b.webm"],
            ["items/2/a%23.webm", "items/2/f/ok.webm"],
        );
        assert_eq!(invalid, Artwork::default());
    }

    #[test]
    fn only_steam_community_image_paths_and_matching_item_classes_are_used() {
        for path in [
            "https://example.test/items/123/a.png",
            "items/0/a.png",
            "items/123/../a.gif",
            "items/123/%2f.png",
            "items/123/file.mp4",
            "items/123/file.jpg?next=123",
            "items/123/x\\a.png",
            "items/123/x.png#hash",
        ] {
            assert!(image(path).is_none(), "{path}");
        }
        let raw = ProfileItem {
            id: 17,
            class: Some(14),
            title: "Test\u{202e} title".into(),
            small: "items/123/../../x".into(),
            large: "items/123/large_a-1.webp".into(),
            ..Default::default()
        };
        let data = OwnedItems {
            frames: vec![raw.clone(), ProfileItem::default()],
            avatars: vec![raw.clone()],
            ..Default::default()
        };
        let items = data.items().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Test title");
        assert_eq!(
            items[0].art.poster.as_deref(),
            Some(
                "https://shared.fastly.steamstatic.com/community_assets/images/items/123/large_a-1.webp"
            )
        );
        let bad = EquippedItems {
            background: Some(raw),
            ..Default::default()
        };
        assert_eq!(bad.ids(&mut []), Err(Error::Unavailable));
    }

    #[test]
    fn successful_reply_requires_an_authenticated_matching_session() {
        let mut state = ConnectionState {
            steamid: Some(LOGIN.owner),
            client_session_id: Some(LOGIN.session_id),
            ..Default::default()
        };
        assert_eq!(Login::verified(&state, LOGIN.owner, 7), Ok(LOGIN));
        assert!(Login::verified(&state, LOGIN.owner + 1, 7).is_err());
        state.client_session_id = None;
        assert!(Login::verified(&state, LOGIN.owner, 7).is_err());
        let mut packet = Packet {
            emsg: EMsg::ServiceMethodResponse.raw(),
            header: CMsgProtoBufHeader::default(),
            body: Default::default(),
        };
        assert!(decode::<Empty>(packet.clone(), LOGIN).is_err());
        packet.header.eresult = Some(15);
        assert_eq!(
            decode::<Empty>(packet.clone(), LOGIN).unwrap_err(),
            Error::Rejected(15)
        );
        packet.header.eresult = Some(1);
        assert!(decode::<Empty>(packet.clone(), LOGIN).is_ok());
        packet.header.steamid = Some(LOGIN.owner + 1);
        assert!(decode::<Empty>(packet.clone(), LOGIN).is_err());
        packet.header.steamid = Some(LOGIN.owner);
        packet.header.client_sessionid = Some(LOGIN.session_id + 1);
        assert!(decode::<Empty>(packet, LOGIN).is_err());
    }

    // No network or credentials. Capture the number and destination of writes.
    struct Offline {
        items: Vec<Item>,
        before: Equipped,
        after: Result<Equipped>,
        fail: Option<Error>,
        write: Cell<Option<(Slot, Option<u64>)>>,
    }

    fn wearing(slot: Slot, id: u64) -> Equipped {
        let mut equipped = Equipped::default();
        equipped[slot as usize] = Some(id);
        equipped
    }

    impl Default for Offline {
        fn default() -> Self {
            Self {
                items: vec![Item {
                    id: 17,
                    slot: Slot::Frame,
                    name: "Frame".into(),
                    art: Artwork::default(),
                }],
                before: Equipped::default(),
                after: Ok(wearing(Slot::Frame, 17)),
                fail: None,
                write: Cell::new(None),
            }
        }
    }

    impl Player for Offline {
        async fn owned(&self) -> Result<Vec<Item>> {
            Ok(self.items.clone())
        }
        async fn equipped(&self, _: &mut [Item]) -> Result<Equipped> {
            if self.write.get().is_none() {
                Ok(self.before)
            } else {
                self.after
            }
        }
        async fn set(&self, slot: Slot, id: Option<u64>) -> Result<()> {
            assert!(
                self.write.replace(Some((slot, id))).is_none(),
                "write was retried"
            );
            self.fail.map_or(Ok(()), Err)
        }
    }

    async fn loaded() -> (Arc<Gate>, Choice) {
        let gate = Arc::new(Gate::default());
        gate.account.set((LOGIN.owner, LOGIN.generation)).unwrap();
        let source = sync(&Offline::default(), &gate, LOGIN, None).await.unwrap();
        (
            gate,
            Choice {
                source,
                slot: Slot::Frame,
                target: Some(17),
            },
        )
    }

    #[tokio::test]
    async fn snapshots_cannot_cross_accounts_generations_or_connection_instances() {
        let service = crate::social::Service::default();
        let other = crate::social::Service::default();
        let api = &service.handle;
        for service in [&service, &other] {
            service.set_owner(Some(LOGIN.owner));
            service.handle.bind_wardrobe(LOGIN.owner, LOGIN.generation);
        }
        api.bind_wardrobe(LOGIN.owner + 1, 8);
        let w = sync(&Offline::default(), &api.wardrobe, LOGIN, None)
            .await
            .unwrap();
        assert!(w.matches(api, LOGIN.owner, 7));
        assert!(!w.matches(api, LOGIN.owner + 1, 7));
        assert!(!w.matches(api, LOGIN.owner, 8));
        assert!(!w.matches(&other.handle, LOGIN.owner, 7));
        assert_eq!(
            api.wardrobe(LOGIN.owner, 8).await.unwrap_err(),
            Error::Stale
        );
        assert_eq!(
            api.equip(LOGIN.owner, 7, &w, Slot::Avatar, 17)
                .await
                .unwrap_err(),
            Error::Stale
        );
        assert_eq!(
            api.equip(LOGIN.owner, 7, &w, Slot::Frame, 0)
                .await
                .unwrap_err(),
            Error::Stale
        );
        assert_eq!(
            api.equip(LOGIN.owner, 7, &w, Slot::Frame, 18)
                .await
                .unwrap_err(),
            Error::Stale
        );
        assert_eq!(
            api.unequip(LOGIN.owner, 7, &w, Slot::Frame)
                .await
                .unwrap_err(),
            Error::Stale
        );
    }

    #[tokio::test]
    async fn traded_or_externally_changed_items_fail_before_any_write() {
        for server in [
            Offline {
                items: vec![],
                ..Default::default()
            },
            Offline {
                before: wearing(Slot::Frame, 18),
                ..Default::default()
            },
            Offline {
                before: wearing(Slot::Frame, 17),
                ..Default::default()
            },
        ] {
            let (gate, choice) = loaded().await;
            assert_eq!(
                sync(&server, &gate, LOGIN, Some(&choice))
                    .await
                    .unwrap_err(),
                Error::Stale
            );
            assert!(server.write.get().is_none());
        }
    }

    #[tokio::test]
    async fn mini_profile_requires_its_own_item_and_readback() {
        let item = ProfileItem {
            id: 27,
            class: Some(13),
            large: "items/456/card.jpg".into(),
            small: "items/456/thumb.jpg".into(),
            ..Default::default()
        };
        let items = OwnedItems {
            backgrounds: vec![item.clone()],
            mini_backgrounds: vec![item],
            ..Default::default()
        }
        .items()
        .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].slot, Slot::MiniProfile);
        assert!(items[0]
            .art
            .poster
            .as_deref()
            .unwrap()
            .ends_with("/card.jpg"));
        for reply in [Slot::Background, Slot::MiniProfile] {
            let gate = Arc::new(Gate::default());
            gate.account.set((LOGIN.owner, LOGIN.generation)).unwrap();
            let mut after = wearing(Slot::Background, 42);
            after[reply as usize] = Some(27);
            let server = Offline {
                items: items.clone(),
                before: wearing(Slot::Background, 42),
                after: Ok(after),
                ..Default::default()
            };
            let source = sync(&server, &gate, LOGIN, None).await.unwrap();
            let mut choice = Choice {
                source,
                slot: Slot::Background,
                target: Some(27),
            };
            assert_eq!(
                sync(&server, &gate, LOGIN, Some(&choice))
                    .await
                    .unwrap_err(),
                Error::Stale
            );
            assert!(server.write.get().is_none());
            choice.slot = Slot::MiniProfile;
            let result = sync(&server, &gate, LOGIN, Some(&choice)).await;
            assert_eq!(server.write.get(), Some((Slot::MiniProfile, Some(27))));
            if reply == Slot::MiniProfile {
                let updated = result.unwrap();
                assert_eq!(updated.equipped(Slot::Background), Some(42));
                assert_eq!(updated.equipped(Slot::MiniProfile), Some(27));
            } else {
                assert_eq!(result.unwrap_err(), Error::Unconfirmed);
            }
        }
    }

    #[tokio::test]
    async fn removal_targets_only_the_confirmed_slot_and_requires_a_fresh_readback() {
        for slot in Slot::ALL {
            let before = [Some(17), Some(18), Some(19), Some(20)];
            let mut cleared = before;
            cleared[slot as usize] = None;
            for after in [Ok(cleared), Ok(before), Err(Error::Unavailable)] {
                let gate = Arc::new(Gate::default());
                gate.account.set((LOGIN.owner, LOGIN.generation)).unwrap();
                let server = Offline {
                    before,
                    after,
                    ..Default::default()
                };
                let choice = Choice {
                    source: sync(&server, &gate, LOGIN, None).await.unwrap(),
                    slot,
                    target: None,
                };
                let result = sync(&server, &gate, LOGIN, Some(&choice)).await;
                assert_eq!(server.write.get(), Some((slot, None)));
                if after == Ok(cleared) {
                    assert_eq!(result.unwrap().equipped, cleared);
                } else {
                    assert_eq!(result.unwrap_err(), Error::Unconfirmed);
                }
                assert_eq!(
                    sync(&server, &gate, LOGIN, Some(&choice))
                        .await
                        .unwrap_err(),
                    Error::Stale
                );
            }
        }
    }

    #[tokio::test]
    async fn removal_never_clears_an_item_swapped_in_since_preview() {
        for before in [Equipped::default(), wearing(Slot::Avatar, 12)] {
            let gate = Arc::new(Gate::default());
            gate.account.set((LOGIN.owner, LOGIN.generation)).unwrap();
            let mut server = Offline {
                before: wearing(Slot::Avatar, 11),
                ..Default::default()
            };
            let choice = Choice {
                source: sync(&server, &gate, LOGIN, None).await.unwrap(),
                slot: Slot::Avatar,
                target: None,
            };
            server.before = before;
            assert_eq!(
                sync(&server, &gate, LOGIN, Some(&choice))
                    .await
                    .unwrap_err(),
                Error::Stale
            );
            assert!(server.write.get().is_none());
        }
    }

    #[tokio::test]
    async fn one_setter_and_a_matching_readback_are_both_required() {
        for (fail, after, expected) in [
            (None, Ok(wearing(Slot::Frame, 17)), None),
            (
                None,
                Ok(wearing(Slot::Avatar, 17)),
                Some(Error::Unconfirmed),
            ),
            (None, Err(Error::Unavailable), Some(Error::Unconfirmed)),
            (
                Some(Error::Rejected(15)),
                Ok(Equipped::default()),
                Some(Error::Rejected(15)),
            ),
            (
                Some(Error::Unavailable),
                Ok(Equipped::default()),
                Some(Error::Unconfirmed),
            ),
        ] {
            let (gate, choice) = loaded().await;
            let server = Offline {
                fail,
                after,
                ..Default::default()
            };
            let result = sync(&server, &gate, LOGIN, Some(&choice)).await;
            assert_eq!(result.as_ref().err().copied(), expected);
            if let Ok(w) = result {
                assert_eq!(w.equipped(Slot::Frame), Some(17));
            }
            assert_eq!(server.write.get(), Some((Slot::Frame, Some(17))));
            assert_eq!(
                sync(&server, &gate, LOGIN, Some(&choice))
                    .await
                    .unwrap_err(),
                Error::Stale
            );
        }
    }
}
