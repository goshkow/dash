//! Friends of the signed-in Epic account. EOS presence has its own SDK session
//! and opaque handles. Never address a request using a handle or a display name.
use super::profiles::epic_id;
use crate::model::{Availability, Contact, Store};
use egs_api::EpicGames;
use reqwest::{Client, Method, RequestBuilder, StatusCode, Url};
use serde::{de::DeserializeOwned, Deserialize};
mod aliases;
pub(crate) use aliases::{save_alias, valid_alias, ALIAS_MAX};
use std::{
    collections::{BTreeMap, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

pub const CHAT_HELP: &str =
    "https://www.epicgames.com/help/c-32735058/c-36403860/epic-games-launcher-a18045145";

// Same account and friends services as egs-api. Decode just the fields DASH
// needs, since pending requests can omit fields required on accepted friends.
const ACCOUNTS: &str =
    "https://account-public-service-prod03.ol.epicgames.com/account/api/public/account";
const FRIENDS: &str = "https://friends-public-service-prod06.ol.epicgames.com/friends/api";
const SIGN_IN: &str = "Войдите в Epic Games ещё раз";
const CHANGED: &str = "Список друзей изменился. Обновите его и проверьте заявку";
pub(super) const NETWORK: &str = "Нет ответа от Epic Games. Проверьте соединение";
pub(super) const RATE_LIMIT: &str = "Слишком много запросов к Epic Games. Подождите немного";
const INVALID: &str = "Не удалось проверить данные Epic Games";
const NOT_FOUND: &str = "Игрок не найден. Проверьте имя или ID Epic Games";
const FORBIDDEN: &str = "Epic Games ограничила это действие для аккаунта";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub id: u64,
    pub account: String,
    pub name: String,
    owner: String,
}

#[derive(Clone)]
pub struct PublicProfile {
    pub peer: Peer,
    pub steam: Option<u64>,
    pub steam_name: Option<String>,
    pub consoles: Vec<(&'static str, String)>,
}

impl PublicProfile {
    pub fn display_name(&self) -> &str {
        // The list uses an ID-based fallback to distinguish unnamed contacts.
        // In the card the full ID already has a separate, copyable field.
        if self.peer.name.strip_prefix("Epic ") == Some(self.peer.account.as_str()) {
            "Имя недоступно"
        } else {
            &self.peer.name
        }
    }
}

#[derive(Default, Clone)]
pub struct Roster {
    pub contacts: Vec<Contact>,
    pub incoming: Vec<Peer>,
    pub outgoing: Vec<Peer>,
    friends: HashMap<u64, PublicProfile>,
    // Private to the signed-in roster. Never copy into Contact or the public
    // profile cache, both of which may outlive this session.
    aliases: HashMap<u64, String>,
}

impl Roster {
    pub(super) fn forget(&mut self, id: u64) {
        self.contacts.retain(|p| p.id != id);
        self.incoming.retain(|p| p.id != id);
        self.outgoing.retain(|p| p.id != id);
        self.friends.remove(&id);
        self.aliases.remove(&id);
    }

    pub fn friend(&self, id: u64) -> Option<&Peer> {
        self.friends.get(&id).map(|p| &p.peer)
    }

    pub fn profile(&self, owner: &str, id: u64) -> Option<&PublicProfile> {
        let profile = self.friends.get(&id)?;
        // The signed-in ID is already normalized in the usual roster path.
        if owner.bytes().any(|c| c.is_ascii_uppercase()) {
            verify_target(&owner.to_ascii_lowercase(), &profile.peer).ok()?;
        } else {
            verify_target(owner, &profile.peer).ok()?;
        }
        Some(profile)
    }

    #[cfg(any(test, feature = "previews"))]
    pub fn preview() -> (String, Self) {
        let owner = "a".repeat(32);
        let account = "86fc27d30a9648528bd14a0cc9396ffe";
        let friend = Profile {
            id: account.into(),
            display_name: Some("Mira".into()),
            external_auths: Some(serde_json::json!({
                "steam": {"type": "steam", "accountId": account,
                    "externalAuthId": "76561197960265772", "externalDisplayName": "Mira"},
                "psn": {"type": "psn", "accountId": account, "externalDisplayName": "Mira_Sky"},
                "xbl": {"type": "xbl", "accountId": account, "externalDisplayName": "MiraSky"}
            })),
        };
        let states = Relations::from([(account.to_owned(), Relation::Friend)]);
        let mut cache = Cache::default();
        let ids = cache.missing(&owner, &states, Instant::now());
        cache.store(&states, &ids, vec![friend]).unwrap();
        let mut roster = cache.roster(&states).unwrap();
        roster.aliases.insert(contact_id(account), "Мира".into());
        (owner, roster)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Add,
    Accept,
    Decline,
    Cancel,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Relation {
    Friend,
    Incoming,
    Outgoing,
    Unknown,
}
type Relations = BTreeMap<String, Relation>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    account_id: String,
    status: String,
    direction: Option<String>,
}

fn relations(owner: &str, entries: Vec<Entry>) -> Result<Relations> {
    let mut result = Relations::new();
    for row in entries {
        let account = row.account_id.to_ascii_lowercase();
        if !epic_id(&account) || account == owner {
            return Err(INVALID);
        }
        let state = if row.status.eq_ignore_ascii_case("ACCEPTED") {
            Relation::Friend
        } else if row.status.eq_ignore_ascii_case("PENDING") {
            match row.direction.as_deref() {
                Some(d) if d.eq_ignore_ascii_case("INBOUND") => Relation::Incoming,
                Some(d) if d.eq_ignore_ascii_case("OUTBOUND") => Relation::Outgoing,
                _ => Relation::Unknown,
            }
        } else {
            Relation::Unknown
        };
        if result
            .insert(account, state)
            .is_some_and(|old| old != state)
        {
            return Err(CHANGED);
        }
    }
    Ok(result)
}

// Preserve the contact keys used by DASH before pending invitations were added.
pub(crate) fn contact_id(account: &str) -> u64 {
    let mut h = DefaultHasher::new();
    account.hash(&mut h);
    h.finish()
}

// Both Epic's REST profile and the optional EOS adapter expose Steam IDs
// as decimal text. Accept only the canonical ID of an individual account.
pub(crate) fn linked_steam_id(raw: &str) -> Option<u64> {
    let id = raw.parse::<u64>().ok()?;
    (dash_cm::is_person(id) && raw == id.to_string()).then_some(id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    id: String,
    display_name: Option<String>,
    external_auths: Option<serde_json::Value>,
}

impl Profile {
    fn unnamed(account: &str) -> Self {
        Self {
            id: account.to_owned(),
            display_name: None,
            external_auths: None,
        }
    }

    fn auth(&self, kind: &str) -> Option<&serde_json::Value> {
        let auth = self.external_auths.as_ref()?.get(kind)?;
        if !auth.get("type")?.as_str()?.eq_ignore_ascii_case(kind)
            || !auth
                .get("accountId")?
                .as_str()?
                .eq_ignore_ascii_case(&self.id)
        {
            return None;
        }
        Some(auth)
    }

    fn linked_steam(&self) -> Option<u64> {
        let raw = self.auth("steam")?.get("externalAuthId")?.as_str()?;
        linked_steam_id(raw)
    }

    fn public_name(&self, kind: &str) -> Option<String> {
        let name = self
            .auth(kind)?
            .get("externalDisplayName")?
            .as_str()?
            .trim();
        safe_display_name(name).then(|| name.to_owned())
    }

    fn public_profile(&self, owner: &str, accepted: bool) -> Result<PublicProfile> {
        let peer = self.peer(owner)?;
        // Keep only public display names and the verified Steam destination.
        // Requests never retain external identities.
        let steam = if accepted { self.linked_steam() } else { None };
        let mut consoles = Vec::new();
        if accepted {
            for (kind, platform) in [
                ("psn", "PlayStation"),
                ("xbl", "Xbox"),
                ("nintendo", "Nintendo"),
            ] {
                if let Some(name) = self.public_name(kind) {
                    consoles.push((platform, name));
                }
            }
        }
        Ok(PublicProfile {
            peer,
            steam,
            steam_name: steam.and_then(|_| self.public_name("steam")),
            consoles,
        })
    }

    fn peer(&self, owner: &str) -> Result<Peer> {
        let account = self.id.to_ascii_lowercase();
        if !epic_id(&account) {
            return Err(INVALID);
        }
        if owner == account {
            return Err("Это ваш аккаунт Epic Games");
        }
        let name = self
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| valid_name(s))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Epic {account}"));
        Ok(Peer {
            id: contact_id(&account),
            account,
            name,
            owner: owner.to_owned(),
        })
    }
}

fn safe_display_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.chars().any(|c| {
            c.is_control()
                || matches!(c, '@' | '/' | '\\' | '\u{061c}' | '\u{feff}')
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}')
        })
}

fn valid_name(s: &str) -> bool {
    safe_display_name(s) && !matches!(s, "." | "..") && !s.contains(['?', '#', '%'])
}

struct Cached {
    state: Relation,
    profile: PublicProfile,
}

/// One cache per signed-in worker. Only display data survives between polls.
/// A change in the relationship invalidates the linked profile immediately.
#[derive(Default)]
pub(super) struct Cache {
    owner: String,
    expires: Option<Instant>,
    entries: BTreeMap<String, Cached>,
}

impl Cache {
    fn missing<'a>(&mut self, owner: &str, states: &'a Relations, now: Instant) -> Vec<&'a str> {
        if self.owner != owner || self.expires.is_none_or(|expiry| now >= expiry) {
            self.entries.clear();
            self.owner = owner.to_owned();
            self.expires = Some(now + Duration::from_secs(15 * 60));
        }
        self.entries
            .retain(|id, row| states.get(id) == Some(&row.state));
        states
            .iter()
            .filter_map(|(id, state)| {
                (*state != Relation::Unknown && !self.entries.contains_key(id))
                    .then_some(id.as_str())
            })
            .collect()
    }

    fn store(&mut self, states: &Relations, ids: &[&str], profiles: Vec<Profile>) -> Result<()> {
        let mut by_id = HashMap::new();
        for profile in profiles {
            // Ambiguous rows must never select a linked identity by response order.
            by_id
                .entry(profile.id.to_ascii_lowercase())
                .and_modify(|entry| *entry = None)
                .or_insert(Some(profile));
        }
        for &id in ids {
            // Epic may omit accounts without a public display name.
            let profile = by_id
                .remove(id)
                .flatten()
                .unwrap_or_else(|| Profile::unnamed(id));
            let state = *states.get(id).ok_or(INVALID)?;
            let row = Cached {
                state,
                profile: profile.public_profile(&self.owner, state == Relation::Friend)?,
            };
            self.entries.insert(id.to_owned(), row);
        }
        Ok(())
    }

    async fn fill<'a, F>(
        &mut self,
        states: &Relations,
        ids: &'a [&'a str],
        mut fetch: impl FnMut(&'a [&'a str]) -> F,
    ) where
        F: std::future::Future<Output = Result<Vec<Profile>>>,
    {
        for group in ids.chunks(50) {
            match fetch(group).await {
                Ok(profiles) => {
                    let _ = self.store(states, group, profiles);
                }
                // A malformed profile batch says nothing about the next group.
                Err(INVALID) => continue,
                // Stop on transport, authentication, rate limiting or service errors.
                Err(_) => break,
            }
        }
    }

    fn roster(&self, states: &Relations) -> Result<Roster> {
        let mut result = Roster::default();
        for (id, &state) in states {
            if state == Relation::Unknown {
                continue;
            }
            // Relationship changes take effect even if a separate profile request
            // failed. Leave these placeholders uncached so the next poll retries.
            let profile = match self.entries.get(id).filter(|row| row.state == state) {
                Some(row) => row.profile.clone(),
                None => Profile::unnamed(id).public_profile(&self.owner, false)?,
            };
            match state {
                Relation::Incoming => result.incoming.push(profile.peer),
                Relation::Outgoing => result.outgoing.push(profile.peer),
                Relation::Friend => {
                    let peer = &profile.peer;
                    result.contacts.push(Contact {
                        id: peer.id,
                        name: peer.name.clone(),
                        store: Store::Epic,
                        availability: Availability::Unknown,
                        app: 0,
                        game: String::new(),
                        detail: String::new(),
                        photo_url: String::new(),
                        avatar: String::new(),
                        minutes: 0,
                        linked_steam: profile.steam,
                        played: Default::default(),
                        last_played: Default::default(),
                    });
                    if result.friends.insert(peer.id, profile).is_some() {
                        return Err(INVALID);
                    }
                }
                Relation::Unknown => continue,
            }
        }
        result
            .contacts
            .sort_by_cached_key(|p| p.name.to_lowercase());
        result
            .incoming
            .sort_by_cached_key(|p| p.name.to_lowercase());
        result
            .outgoing
            .sort_by_cached_key(|p| p.name.to_lowercase());
        Ok(result)
    }
}

struct Session {
    client: Client,
    owner: String,
    token: String,
}

impl Session {
    fn new(api: &EpicGames) -> Result<Self> {
        let user = api.user_details();
        let owner = user
            .account_id
            .as_deref()
            .filter(|s| epic_id(s))
            .ok_or(SIGN_IN)?;
        let token = user
            .access_token()
            .filter(|s| !s.is_empty())
            .ok_or(SIGN_IN)?;
        let client = super::epic_chat::client().map_err(|_| NETWORK)?;
        Ok(Self {
            client,
            owner: owner.to_ascii_lowercase(),
            token: token.to_owned(),
        })
    }

    async fn read<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        let mut response = request
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| NETWORK)?;
        if response.url().as_str().starts_with(FRIENDS) {
            super::epic_chat::note_read_limit(&response);
        }
        check_status(response.status())?;
        let mut data = Vec::new();
        while let Some(bytes) = response.chunk().await.map_err(|_| NETWORK)? {
            if data.len() + bytes.len() > 2 * 1024 * 1024 {
                return Err(INVALID);
            }
            data.extend_from_slice(&bytes);
        }
        serde_json::from_slice(&data).map_err(|_| INVALID)
    }

    async fn states(&self) -> Result<Relations> {
        let request = self.client.get(format!(
            "{FRIENDS}/public/friends/{}?includePending=true",
            self.owner
        ));
        relations(&self.owner, self.read(request).await?)
    }

    async fn profiles(&self, ids: &[&str]) -> Result<Vec<Profile>> {
        let mut url = Url::parse(ACCOUNTS).map_err(|_| INVALID)?;
        url.query_pairs_mut()
            .extend_pairs(ids.iter().map(|id| ("accountId", *id)));
        self.read(self.client.get(url)).await
    }
}

fn check_status(code: StatusCode) -> Result<()> {
    match code {
        StatusCode::UNAUTHORIZED => Err(SIGN_IN),
        StatusCode::FORBIDDEN => Err(FORBIDDEN),
        StatusCode::NOT_FOUND => Err(NOT_FOUND),
        StatusCode::CONFLICT => Err(CHANGED),
        StatusCode::TOO_MANY_REQUESTS => Err(RATE_LIMIT),
        c if c.is_success() => Ok(()),
        _ => Err("Epic Games не подтвердила запрос"),
    }
}

pub(super) async fn load(api: &EpicGames, cache: &mut Cache) -> Option<Roster> {
    let session = Session::new(api).ok()?;
    let (states, aliases) = session.summary().await.ok()?;
    let ids = cache.missing(&session.owner, &states, Instant::now());
    // Reserve the first eight seconds of the poll for the relationship request.
    // Supplemental account data is optional, even on a large roster.
    let _ = tokio::time::timeout(
        Duration::from_secs(12),
        cache.fill(&states, &ids, |group| session.profiles(group)),
    )
    .await;
    let mut roster = cache.roster(&states).ok()?;
    roster.aliases = aliases;
    Some(roster)
}

fn lookup_url(input: &str) -> Result<Url> {
    if !valid_name(input) {
        return Err("Введите имя или ID Epic Games");
    }
    let mut url = Url::parse(ACCOUNTS).map_err(|_| INVALID)?;
    {
        let mut path = url.path_segments_mut().map_err(|_| INVALID)?;
        if epic_id(input) {
            path.push(&input.to_ascii_lowercase());
        } else {
            path.push("displayName").push(input);
        }
    }
    Ok(url)
}

pub async fn lookup(api: &EpicGames, name: &str) -> Result<Peer> {
    let input = name.trim();
    let url = lookup_url(input)?;
    let session = Session::new(api)?;
    let profile: Profile = session.read(session.client.get(url)).await?;
    let peer = profile.peer(&session.owner)?;
    let matches = if epic_id(input) {
        peer.account.eq_ignore_ascii_case(input)
    } else {
        peer.name.to_lowercase() == input.to_lowercase()
    };
    matches.then_some(peer).ok_or(NOT_FOUND)
}

fn method(action: Action, state: Option<Relation>) -> Result<Method> {
    match (action, state) {
        (Action::Add, None) | (Action::Accept, Some(Relation::Incoming)) => Ok(Method::POST),
        (Action::Remove, Some(Relation::Friend))
        | (Action::Decline, Some(Relation::Incoming))
        | (Action::Cancel, Some(Relation::Outgoing)) => Ok(Method::DELETE),
        (Action::Add, Some(Relation::Friend)) => Err("Вы уже друзья в Epic Games"),
        (Action::Add, Some(Relation::Outgoing)) => Err("Заявка уже отправлена"),
        (Action::Add, Some(Relation::Incoming)) => {
            Err("У вас есть входящая заявка от этого игрока")
        }
        _ => Err(CHANGED),
    }
}

fn verify_target(owner: &str, target: &Peer) -> Result<()> {
    if owner != target.owner
        || owner.eq_ignore_ascii_case(&target.account)
        || !epic_id(&target.account)
        || contact_id(&target.account) != target.id
    {
        return Err(CHANGED);
    }
    Ok(())
}

/// Re-check an accepted friendship before sending, independently of the
/// cached contact list. Pending, blocked or unknown entries cannot authorize it.
pub(crate) async fn confirmed_friend(api: &EpicGames, owner: &str, peer: &str) -> Result<()> {
    let session = Session::new(api)?;
    if !session.owner.eq_ignore_ascii_case(owner)
        || !epic_id(peer)
        || peer.eq_ignore_ascii_case(owner)
    {
        return Err(CHANGED);
    }
    let states = session.states().await?;
    if states.get(&peer.to_ascii_lowercase()) != Some(&Relation::Friend) {
        return Err("Epic Games не подтвердила дружбу с этим игроком.");
    }
    Ok(())
}

/// Only after explicit user confirmation. Epic reuses POST for add/accept and
/// DELETE for cancel/decline/remove, so a stale request must fail closed.
pub(crate) async fn apply(
    api: &EpicGames,
    action: Action,
    target: &Peer,
    change: super::epic::FriendChange,
) -> Result<()> {
    let session = Session::new(api)?;
    verify_target(&session.owner, target)?;
    if !change.current() {
        return Err(CHANGED);
    }
    let states = session.states().await?;
    let method = method(action, states.get(&target.account).copied())?;
    if !change.current() {
        return Err(CHANGED);
    }
    let url = format!("{FRIENDS}/v1/{}/friends/{}", session.owner, target.account);
    let response = session
        .client
        .request(method, url)
        .bearer_auth(&session.token)
        .send()
        .await
        .map_err(|_| "Нет подтверждения от Epic Games. Обновите список друзей")?;
    check_status(response.status())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OWNER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const A: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const B: &str = "cccccccccccccccccccccccccccccccc";
    const C: &str = "dddddddddddddddddddddddddddddddd";

    fn states(data: serde_json::Value) -> Result<Relations> {
        relations(OWNER, serde_json::from_value(data).unwrap())
    }

    #[test]
    fn pending_contacts_are_separate_and_matched_by_id() {
        let states = states(json!([
            {"accountId":A, "status":"ACCEPTED", "favorite":true},
            {"accountId":B, "status":"Pending", "direction":"INBOUND"},
            {"accountId":B.to_uppercase(), "status":"pending", "direction":"inbound"},
            {"accountId":C, "status":"PENDING", "direction":"OUTBOUND"}
        ]))
        .unwrap();
        let profiles = serde_json::from_value(json!([
            {"id":B, "displayName":"Ник"},
            {"id":OWNER, "displayName":"Не из списка"},
            {"id":A, "displayName":"Ник", "externalAuths":{"steam":{
                "type":"steam", "accountId":A, "externalAuthId":"76561197960265730"
            }}}
        ]))
        .unwrap();
        let mut cache = Cache::default();
        let ids = cache.missing(OWNER, &states, Instant::now());
        cache.store(&states, &ids, profiles).unwrap();
        let roster = cache.roster(&states).unwrap();
        assert_eq!(roster.contacts.len(), 1);
        let contact = &roster.contacts[0];
        assert_eq!(contact.linked_steam, Some(76561197960265730));
        assert_eq!(roster.friend(contact.id).unwrap().account, A);
        assert_eq!(roster.incoming.len(), 1);
        assert_eq!(roster.incoming[0].account, B);
        assert_eq!(roster.outgoing[0].name, format!("Epic {C}"));
        assert!(roster.friend(roster.incoming[0].id).is_none());
    }

    #[test]
    fn malformed_or_ambiguous_relationships_cannot_authorize_changes() {
        for id in ["../other", "", OWNER] {
            assert!(states(json!([{"accountId":id, "status":"ACCEPTED"}])).is_err());
        }
        assert_eq!(
            states(json!([
                {"accountId":A, "status":"ACCEPTED"},
                {"accountId":A, "status":"PENDING", "direction":"OUTBOUND"}
            ])),
            Err(CHANGED)
        );
        let partial = states(json!([
            {"accountId":A, "status":"PENDING"},
            {"accountId":B, "status":"BLOCKED"}
        ]))
        .unwrap();
        assert!(method(Action::Add, partial.get(A).copied()).is_err());
        assert!(method(Action::Add, partial.get(B).copied()).is_err());
        assert!(Cache::default()
            .missing(OWNER, &partial, Instant::now())
            .is_empty());
    }

    #[test]
    fn cache_tracks_membership_owner_and_expiry() {
        let now = Instant::now();
        let mut cache = Cache::default();
        let mut states = Relations::from([
            (A.to_owned(), Relation::Friend),
            (B.to_owned(), Relation::Incoming),
        ]);
        let ids = cache.missing(OWNER, &states, now);
        assert_eq!(ids, vec![A, B]);
        cache.store(&states, &ids, vec![]).unwrap();
        assert!(cache.missing(OWNER, &states, now).is_empty());
        states.remove(A);
        states.insert(B.to_owned(), Relation::Friend);
        let ids = cache.missing(OWNER, &states, now);
        assert_eq!(ids, vec![B]);
        assert!(cache.entries.is_empty());
        cache.store(&states, &ids, vec![]).unwrap();
        assert_eq!(cache.missing(C, &states, now), vec![B]);
        cache.store(&states, &ids, vec![]).unwrap();
        assert_eq!(
            cache.missing(C, &states, now + Duration::from_secs(901)),
            vec![B]
        );
    }

    #[test]
    fn profile_outage_cannot_restore_revoked_friends_or_delay_requests() {
        let now = Instant::now();
        let mut cache = Cache::default();
        let mut states = Relations::from([
            (A.to_owned(), Relation::Friend),
            (B.to_owned(), Relation::Friend),
        ]);
        let profiles = serde_json::from_value(json!([
            {"id":A, "displayName":"Яна"},
            {"id":B, "displayName":"Артём", "externalAuths":{"steam":{
                "type":"steam", "accountId":B, "externalAuthId":"76561197960265772"
            }}}
        ]))
        .unwrap();
        let ids = cache.missing(OWNER, &states, now);
        cache.store(&states, &ids, profiles).unwrap();
        let before = cache.roster(&states).unwrap();
        assert_eq!(
            before.profile(OWNER, contact_id(B)).unwrap().steam,
            Some(76561197960265772)
        );

        states.remove(A);
        states.insert(B.to_owned(), Relation::Incoming);
        states.insert(C.to_owned(), Relation::Friend);
        let ids = cache.missing(OWNER, &states, now);
        assert_eq!(ids, [B, C]);
        // No profile batch completed. The confirmed membership still wins.
        let roster = cache.roster(&states).unwrap();
        assert!(roster.friend(contact_id(A)).is_none());
        assert!(roster.profile(OWNER, contact_id(B)).is_none());
        assert_eq!(roster.incoming[0].name, format!("Epic {B}"));
        assert_eq!(roster.contacts[0].name, format!("Epic {C}"));
        assert_eq!(roster.contacts[0].linked_steam, None);
        assert_eq!(cache.missing(OWNER, &states, now), ids);

        let recovered = serde_json::from_value(json!([{"id":C, "displayName":"Ника"}])).unwrap();
        cache.store(&states, &[C], recovered).unwrap();
        assert_eq!(cache.roster(&states).unwrap().contacts[0].name, "Ника");
        assert_eq!(cache.missing(OWNER, &states, now), [B]);
    }

    #[test]
    fn malformed_profile_group_does_not_hide_later_groups_but_service_errors_stop_reads() {
        let states: Relations = (1..=51)
            .map(|n| (format!("{n:032x}"), Relation::Friend))
            .collect();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        for error in [
            INVALID,
            SIGN_IN,
            NETWORK,
            check_status(StatusCode::TOO_MANY_REQUESTS).unwrap_err(),
        ] {
            let mut cache = Cache::default();
            let ids = cache.missing(OWNER, &states, Instant::now());
            let mut calls = Vec::new();
            runtime.block_on(cache.fill(&states, &ids, |group| {
                calls.push(group.len());
                async move {
                    if group.len() == 50 {
                        return Err(error);
                    }
                    let mut profile = Profile::unnamed(group[0]);
                    profile.display_name = Some("Ника".into());
                    Ok(vec![profile])
                }
            }));
            let roster = cache.roster(&states).unwrap();
            assert_eq!(roster.contacts.len(), 51);
            let last = roster.friend(contact_id(ids[50])).unwrap();
            if error == INVALID {
                assert_eq!(calls, [50, 1]);
                assert_eq!(last.name, "Ника");
                assert_eq!(cache.missing(OWNER, &states, Instant::now()).len(), 50);
            } else {
                assert_eq!(calls, [50]);
                assert_eq!(last.name, format!("Epic {}", ids[50]));
            }
        }
    }

    #[test]
    fn duplicate_profile_ids_cannot_select_an_external_account() {
        let states = Relations::from([(A.to_owned(), Relation::Friend)]);
        let profiles = serde_json::from_value(json!([
            {"id":A, "displayName":"Яна"},
            {"id":A.to_uppercase(), "displayName":"Другой", "externalAuths":{"steam":{
                "type":"steam", "accountId":A, "externalAuthId":"76561197960265772"
            }}}
        ]))
        .unwrap();
        let mut cache = Cache::default();
        let ids = cache.missing(OWNER, &states, Instant::now());
        cache.store(&states, &ids, profiles).unwrap();
        let roster = cache.roster(&states).unwrap();
        assert_eq!(roster.contacts[0].linked_steam, None);
        assert_eq!(roster.contacts[0].name, format!("Epic {A}"));
    }

    #[test]
    fn account_switches_and_unverified_steam_links_are_rejected() {
        let profile: Profile = serde_json::from_value(json!({
            "id":A, "displayName":"Оля",
            "externalAuths":{"steam":{
                "type":"steam", "accountId":B, "externalAuthId":"76561197960265730"
            }}
        }))
        .unwrap();
        assert_eq!(profile.linked_steam(), None);
        assert!(profile.peer(A).is_err());
        let mut peer = profile.peer(OWNER).unwrap();
        assert!(verify_target(OWNER, &peer).is_ok());
        assert!(verify_target(C, &peer).is_err());
        peer.account = B.into();
        assert!(verify_target(OWNER, &peer).is_err());
    }

    #[test]
    fn public_links_belong_to_the_accepted_friend_and_current_account() {
        let profile: Profile = serde_json::from_value(json!({
            "id": A, "displayName": "Ника",
            "externalAuths": {
                "steam": {"type": "steam", "accountId": A, "externalAuthId": "76561197960265772",
                    "externalDisplayName": " Nika "},
                "psn": {"type": "psn", "accountId": B, "externalDisplayName": "Other"},
                "xbl": {"type": "XBL", "accountId": A.to_uppercase(), "externalDisplayName": "Nika#34"},
                "nintendo": {"type": "nintendo", "accountId": A, "externalAuthId": "private"},
                "other": {"type": "other", "accountId": A, "externalDisplayName": "Hidden"}
            }
        })).unwrap();
        let public = profile.public_profile(OWNER, true).unwrap();
        assert_eq!(public.display_name(), "Ника");
        assert_eq!(public.steam, Some(76561197960265772));
        assert_eq!(public.steam_name.as_deref(), Some("Nika"));
        assert_eq!(public.consoles, [("Xbox", "Nika#34".to_owned())]);
        let pending = profile.public_profile(OWNER, false).unwrap();
        assert!(
            pending.steam.is_none() && pending.steam_name.is_none() && pending.consoles.is_empty()
        );
        let (owner, roster) = Roster::preview();
        let id = roster.contacts[0].id;
        assert!(roster.profile(&owner, id).is_some());
        assert!(roster.profile(&owner.to_ascii_uppercase(), id).is_some());
        assert!(roster.profile(B, id).is_none());
    }

    #[test]
    fn invalid_links_never_supply_names_or_navigation_targets() {
        for raw in [
            "+76561197960265772",
            "076561197960265772",
            "76561197960265728",
            "109775241001000001",
            "42",
        ] {
            let profile: Profile = serde_json::from_value(json!({
                "id": A, "externalAuths": {
                    "steam": {"type": "steam", "accountId": A, "externalAuthId": raw,
                        "externalDisplayName": "Nika"},
                    "psn": {"type": "xbl", "accountId": A, "externalDisplayName": "Nika"},
                    "xbl": {"type": "xbl", "accountId": A, "externalDisplayName": "private@example.org"},
                    "nintendo": {"type": "nintendo", "accountId": A, "externalDisplayName": "a\u{202e}b"}
                }
            })).unwrap();
            let public = profile.public_profile(OWNER, true).unwrap();
            assert_eq!(public.display_name(), "Имя недоступно");
            assert!(
                public.steam.is_none() && public.steam_name.is_none() && public.consoles.is_empty()
            );
        }
    }

    #[test]
    fn lookup_is_confined_to_one_account_path_segment() {
        for input in [
            "",
            "../player",
            "a\\b",
            "abc?x",
            "abc#x",
            "%2F",
            "a\n",
            "a\u{202e}b",
            "a\u{200b}b",
            "private@example.org",
        ] {
            assert!(lookup_url(input).is_err());
        }
        let url = lookup_url("Игрок 1").unwrap();
        assert!(url
            .as_str()
            .starts_with(&format!("{ACCOUNTS}/displayName/")));
        assert!(url.path().ends_with("%201"));
        assert_eq!(
            lookup_url(&A.to_uppercase()).unwrap().as_str(),
            format!("{ACCOUNTS}/{A}")
        );
    }

    #[test]
    fn changes_only_apply_to_the_confirmed_relationship() {
        use Action::*;
        use Relation::*;
        let cases = [
            (Add, None, Method::POST),
            (Accept, Some(Incoming), Method::POST),
            (Decline, Some(Incoming), Method::DELETE),
            (Cancel, Some(Outgoing), Method::DELETE),
            (Remove, Some(Friend), Method::DELETE),
        ];
        for (action, required, verb) in cases {
            for state in [
                None,
                Some(Incoming),
                Some(Outgoing),
                Some(Friend),
                Some(Unknown),
            ] {
                let expected = (state == required).then_some(verb.clone());
                assert_eq!(method(action, state).ok(), expected);
            }
        }
        assert!(check_status(StatusCode::NO_CONTENT).is_ok());
        for code in [302, 401, 403, 404, 409, 429, 500] {
            assert!(check_status(StatusCode::from_u16(code).unwrap()).is_err());
        }
    }
}
