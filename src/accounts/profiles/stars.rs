//! DASH favorites and chat alerts are local to the service account. In particular switching
//! Steam profiles does not reset or transfer the primary Epic user's stars.
use super::Accounts;
use crate::{social_actions::Action, Cx, Launcher, Store};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

type Key = [u8; 16];

#[derive(Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Pair {
    owner: Key,
    peer: Key,
}

// The account book already stores login IDs. Do not copy a second roster or
// friends' names into it. Only a scoped lookup key is needed after a restart.
fn digest(domain: &[u8], key: &[u8]) -> Key {
    Sha256::new()
        .chain_update(domain)
        .chain_update(key)
        .finalize()[..16]
        .try_into()
        .unwrap()
}
fn steam(id: u64) -> Key {
    digest(b"steam/", &id.to_le_bytes())
}
fn epic_id(id: &str) -> Option<[u8; 32]> {
    if !super::epic_id(id) {
        return None;
    }
    let mut lower = [0; 32];
    lower.copy_from_slice(id.as_bytes());
    lower.make_ascii_lowercase();
    Some(lower)
}
fn epic(id: &str) -> Option<Key> {
    Some(digest(b"epic/", &epic_id(id)?))
}
impl Pair {
    fn new(owner: Key, contact: Key) -> Self {
        Self {
            owner,
            peer: digest(&owner, &contact),
        }
    }
}
pub(super) fn read<'de, D: Deserializer<'de>>(d: D) -> Result<HashSet<Pair>, D::Error> {
    // A malformed optional entry must not make DASH forget valid logins.
    let values = serde_json::Value::deserialize(d)?;
    Ok(match values {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect(),
        _ => HashSet::new(),
    })
}

// Use the full account identities for cache hits. Never derive a persistent
// favorite from an in-memory roster index or an EOS handle. Bound the cache
// independently of the size and churn of the roster.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum Identity {
    Steam(u64, u64),
    Epic([u8; 32], [u8; 32]),
}

#[derive(Default)]
pub(super) struct Cache(std::cell::RefCell<std::collections::HashMap<Identity, Pair>>);

impl Cache {
    fn get(&self, id: Identity, make: impl FnOnce() -> Pair) -> Pair {
        let mut keys = self.0.borrow_mut();
        if let Some(pair) = keys.get(&id) {
            return *pair;
        }
        if keys.len() >= 8192 {
            keys.clear();
        }
        let pair = make();
        keys.insert(id, pair);
        pair
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Star,
    Mute,
}

impl super::Book {
    fn marked(&self, mark: Mark, pair: &Pair) -> bool {
        match mark {
            Mark::Star => self.friend_stars.contains(pair),
            Mark::Mute => self.muted_chats.contains(pair),
        }
    }

    fn set_mark(&mut self, mark: Mark, pair: Pair, add: bool) {
        let set = match mark {
            Mark::Star => &mut self.friend_stars,
            Mark::Mute => &mut self.muted_chats,
        };
        if add {
            set.insert(pair);
        } else {
            set.remove(&pair);
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Change {
    mark: Mark,
    pair: Pair,
    profile: u64,
    generation: u64,
    store: Store,
    id: u64,
    before: bool,
    version: u64,
    session: u64,
}

impl Accounts {
    pub(super) fn forget_stars(&mut self, id: &str) {
        self.star_keys.0.get_mut().clear();
        let Some(owner) = epic(id).or_else(|| id.parse().ok().map(steam)) else {
            return;
        };
        let mut changed = false;
        for entries in [&mut self.book.friend_stars, &mut self.book.muted_chats] {
            let old = entries.len();
            entries.retain(|pair| pair.owner != owner);
            changed |= old != entries.len();
        }
        if changed {
            self.stars_version = self.stars_version.wrapping_add(1);
        }
    }

    fn save_mark(&mut self, mark: Mark, pair: Pair, add: bool, persist: bool) -> bool {
        let before = self.book.marked(mark, &pair);
        self.book.set_mark(mark, pair, add);
        if persist && !self.book.save() {
            self.book.set_mark(mark, pair, before);
            return false;
        }
        self.stars_version = self.stars_version.wrapping_add(1);
        true
    }
}
impl Launcher {
    fn friend_key(&self, index: usize) -> Option<Pair> {
        let contact = self.rt.contacts.get(index)?;
        let id = contact.id;
        if self.demo {
            let owner = digest(b"demo", contact.store.icon().as_bytes());
            let peer = if id == 0 {
                digest(b"example", contact.name.as_bytes())
            } else {
                steam(id)
            };
            return Some(Pair::new(owner, peer));
        }
        if self.rt.loading || self.rt.profile_key != self.rt.selected_profile_key() {
            return None;
        }
        match contact.store {
            Store::Steam => {
                let owner = self.rt.steam.id?;
                let api = &self.rt.steam;
                if !api.connected()
                    || api.session.is_none()
                    || api.social.is_none()
                    || !api.members.contains(&id)
                    || owner != self.rt.user
                    || owner == id
                    || !dash_cm::is_person(owner)
                    || !dash_cm::is_person(id)
                {
                    return None;
                }
            }
            Store::Epic => {
                let api = &self.rt.egs;
                if self.rt.epic_live || api.session.is_none() || !api.friends {
                    return None;
                }
            }
            Store::Local => return None,
        }
        self.friend_pair(contact.store, id)
    }

    fn friend_pair(&self, store: Store, id: u64) -> Option<Pair> {
        match store {
            Store::Steam => {
                let owner = self.rt.user;
                Some(
                    self.rt
                        .accounts
                        .star_keys
                        .get(Identity::Steam(owner, id), || {
                            Pair::new(steam(owner), steam(id))
                        }),
                )
            }
            Store::Epic => {
                let api = &self.rt.egs;
                let friend = &api.social.profile(&api.id, id)?.peer;
                let owner = epic_id(&api.id)?;
                let peer = epic_id(&friend.account)?;
                Some(
                    self.rt
                        .accounts
                        .star_keys
                        .get(Identity::Epic(owner, peer), || {
                            Pair::new(digest(b"epic/", &owner), digest(b"epic/", &peer))
                        }),
                )
            }
            Store::Local => None,
        }
    }

    pub(crate) fn friend_starred(&self, i: usize) -> bool {
        let keys = &self.rt.accounts.book.friend_stars;
        !keys.is_empty() && self.friend_key(i).is_some_and(|pair| keys.contains(&pair))
    }
    pub(crate) fn friend_stars_version(&self) -> u64 {
        self.rt
            .accounts
            .stars_version
            .wrapping_add(self.rt.steam.social_epoch.rotate_left(21))
            .wrapping_add(self.rt.egs.social_epoch.rotate_left(32))
    }

    pub(crate) fn friend_muted(&self, i: usize) -> bool {
        let keys = &self.rt.accounts.book.muted_chats;
        !keys.is_empty() && self.friend_key(i).is_some_and(|pair| keys.contains(&pair))
    }

    // An overlay event may arrive before the full Steam contact roster.
    // Bind to the sender and account IDs rather than relying on a row index.
    pub(crate) fn chat_notifications_muted(&self, store: Store, id: u64) -> bool {
        let keys = &self.rt.accounts.book.muted_chats;
        if keys.is_empty() {
            return false;
        }
        if self.demo {
            return self
                .peer_index((store, id))
                .is_some_and(|i| self.friend_muted(i));
        }
        self.friend_pair(store, id)
            .is_some_and(|pair| keys.contains(&pair))
    }

    pub(crate) fn friend_star_action(&self, i: usize) -> Option<Action> {
        self.friend_change(i, Mark::Star).map(Action::Star)
    }
    pub(crate) fn friend_mute_action(&self, i: usize) -> Option<Action> {
        self.friend_change(i, Mark::Mute).map(Action::Mute)
    }
    fn friend_change(&self, i: usize, mark: Mark) -> Option<Change> {
        let contact = self.rt.contacts.get(i)?;
        let pair = self.friend_key(i)?;
        Some(Change {
            mark,
            pair,
            store: contact.store,
            id: contact.id,
            profile: self.rt.profile_key,
            generation: self.request_generation(contact.store),
            before: self.rt.accounts.book.marked(mark, &pair),
            version: self.friend_stars_version(),
            session: self.rt.session,
        })
    }
    pub(crate) fn change_friend_mark(&mut self, change: Change, cx: &mut Cx) {
        let Change {
            mark,
            pair,
            profile,
            generation,
            id,
            store,
            before,
            version,
            session,
        } = change;
        if self.rt.profile_key != profile
            || self.rt.session != session
            || self.request_generation(store) != generation
            || (!self.demo && store == Store::Steam && self.current_friend(store, id).is_none())
            || self.friend_stars_version() != version
            || self.rt.accounts.book.marked(mark, &pair) != before
            || !self
                .rt
                .contacts
                .iter()
                .enumerate()
                .any(|(i, f)| f.id == id && f.store == store && self.friend_key(i) == Some(pair))
        {
            return;
        }
        if !self.rt.accounts.save_mark(mark, pair, !before, !self.demo) {
            self.notice(match mark {
                Mark::Star => "Не удалось сохранить избранных друзей в DASH.",
                Mark::Mute => "Не удалось сохранить настройки уведомлений для этого чата.",
            });
        } else if mark == Mark::Mute && !before {
            self.silence_chat_alerts((store, id), cx);
        }
        cx.notify();
    }
    #[cfg(feature = "previews")]
    pub(crate) fn preview_muted_chats(&mut self) {
        let indices = match self.popup {
            crate::D::Friend(i) => vec![i],
            _ => (0..self.rt.contacts.len()).take(2).collect(),
        };
        self.rt.accounts.book.muted_chats =
            indices.iter().filter_map(|&i| self.friend_key(i)).collect();
        self.rt.accounts.stars_version = self.rt.accounts.stars_version.wrapping_add(1);
    }
    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview_friend_stars(&mut self, indices: &[usize]) {
        self.rt.accounts.book.friend_stars =
            indices.iter().filter_map(|&i| self.friend_key(i)).collect();
        self.rt.accounts.stars_version = self.rt.accounts.stars_version.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::{epic_social::Roster, profiles::Book};
    use gpui::{AppContext, TestAppContext};
    use std::{sync::Arc, time::Instant};

    #[test]
    fn saving_stars_retains_accounts_and_cleans_up_failed_replacements() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("accounts-v2.json");
        let mut book = Book::default();
        book.steam.push(2);
        book.persist_book(&path).unwrap();
        book.friend_stars.insert(Pair::new(steam(2), steam(14)));
        book.persist_book(&path).unwrap();
        let restored: Book = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(restored.steam, vec![2]);
        assert!(restored.friend_stars == book.friend_stars);
        let occupied = root.path().join("folder");
        std::fs::create_dir(&occupied).unwrap();
        assert!(book.persist_book(&occupied).is_err());
        assert_eq!(root.path().read_dir().unwrap().count(), 2);
    }

    #[test]
    fn quiet_chats_survive_restart_and_follow_the_service_account() {
        let mut a = Accounts::default();
        let k = Pair::new(steam(4), steam(11));
        let other = Pair::new(steam(5), steam(11));
        let epic_key = Pair::new(
            epic(&"a".repeat(32)).unwrap(),
            epic(&"b".repeat(32)).unwrap(),
        );
        for key in [k, other, epic_key] {
            assert!(a.save_mark(Mark::Mute, key, true, false));
        }
        assert!(a.save_mark(Mark::Star, k, true, false));
        let mut disk = serde_json::to_value(&a.book).unwrap();
        disk["muted_chats"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"bad":"key"}));
        a.book = serde_json::from_value(disk).unwrap();
        assert_eq!(a.book.muted_chats.len(), 3);
        assert!(a.save_mark(Mark::Mute, k, false, false));
        assert!(a.book.friend_stars.contains(&k));
        assert!(a.book.muted_chats == HashSet::from([other, epic_key]));
        a.forget_stars("5");
        assert!(a.book.muted_chats == HashSet::from([epic_key]));
        a.forget_stars(&"A".repeat(32));
        assert!(a.book.muted_chats.is_empty());
        assert!(a.book.friend_stars.contains(&k));
    }

    #[gpui::test]
    fn quiet_steam_overlay_is_independent_of_contact_metadata(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.demo = false;
            a.rt.user = 71;
            a.rt.contacts.clear();
            a.rt.accounts
                .book
                .muted_chats
                .insert(Pair::new(steam(71), steam(42)));
            assert!(a.chat_notifications_muted(Store::Steam, 42));
            assert!(!a.chat_notifications_muted(Store::Steam, 17));
            a.rt.user = 72;
            assert!(!a.chat_notifications_muted(Store::Steam, 42));
        });
    }

    #[test]
    fn favorites_roundtrip_and_removal_affect_only_one_owner() {
        let ea = "a".repeat(32);
        let eb = "b".repeat(32);
        let ep = "C".repeat(32);
        assert_eq!(epic(&ep), epic(&ep.to_lowercase()));
        assert!(epic("invalid").is_none());
        let keys = [
            Pair::new(epic(&ea).unwrap(), epic(&ep).unwrap()),
            Pair::new(epic(&eb).unwrap(), epic(&ep).unwrap()),
            Pair::new(steam(4), steam(11)),
            Pair::new(steam(5), steam(11)),
        ];
        let mut a = Accounts::default();
        for key in keys {
            assert!(a.save_mark(Mark::Star, key, true, false));
        }
        let mut disk = serde_json::to_value(&a.book).unwrap();
        assert!(!disk.to_string().contains(&ep));
        disk["friend_stars"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"bad":42}));
        a.book = serde_json::from_value(disk).unwrap();
        assert_eq!(a.book.friend_stars.len(), 4);
        a.forget_stars(&ea);
        a.forget_stars("5");
        assert!(a.book.friend_stars == HashSet::from([keys[1], keys[2]]));
        for json in [
            r#"{"steam":[4]}"#,
            r#"{"steam":[4],"friend_stars":"broken"}"#,
        ] {
            let book: Book = serde_json::from_str(json).unwrap();
            assert!(book.friend_stars.is_empty());
            assert_eq!(book.steam, vec![4]);
        }
    }

    #[gpui::test]
    fn star_action_follows_reordered_epic_peer_but_never_another_account(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            let (owner, roster) = Roster::preview();
            a.demo = false;
            a.rt.loading = false;
            a.rt.egs.id = owner.clone();
            a.rt.egs.session = Some(Arc::new(egs_api::EpicGames::new()));
            a.rt.egs.friends = true;
            a.rt.contacts = roster.contacts.clone();
            a.rt.egs.social = roster;
            a.rt.profile_key = a.rt.selected_profile_key();
            let star = a.friend_star_action(0).unwrap();
            let mut other = a.rt.contacts[0].clone();
            other.store = Store::Steam;
            a.rt.contacts.insert(0, other);
            a.social_action(star, cx);
            assert!(!a.friend_starred(0) && a.friend_starred(1));
            let stale = a.friend_star_action(1).unwrap();
            a.rt.egs.social_epoch += 1;
            a.social_action(stale, cx);
            assert!(a.friend_starred(1));
            let stale = a.friend_star_action(1).unwrap();
            a.rt.egs.id = "f".repeat(32);
            assert!(a.friend_star_action(1).is_none());
            a.social_action(stale, cx);
            a.rt.egs.id = owner;
            assert!(a.friend_starred(1));
            let remove = a.friend_star_action(1).unwrap();
            a.social_action(remove, cx);
            a.social_action(star, cx);
            assert!(!a.friend_starred(1));
            a.rt.epic_live = true;
            assert!(a.friend_star_action(1).is_none());
        });
    }
}
