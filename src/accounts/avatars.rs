//! Steam CM roster profiles. A new persona packet can change the avatar without
//! changing the name, and a status-only packet need not contain either field.
use super::{service, Cx, Steam, Store};
use crate::library::network;
use crate::model::{Availability, Contact};
use futures_util::{stream::FuturesUnordered, StreamExt};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::Duration;

const LANES: usize = 6;
type Request = (u64, String);
type Photo = (u64, String, Option<PathBuf>);

pub(super) fn roster_contact(id: u64) -> Contact {
    Contact {
        id,
        store: Store::Steam,
        name: String::new(),
        availability: Availability::Unknown,
        app: 0,
        game: String::new(),
        avatar: String::new(),
        photo_url: String::new(),
        detail: String::new(),
        minutes: 0,
        linked_steam: None,
        played: Default::default(),
        last_played: Default::default(),
    }
}

pub(super) fn url(hash: &[u8]) -> Option<String> {
    use std::fmt::Write;
    if hash.len() != 20 {
        return None;
    }
    let mut value = String::from("https://avatars.fastly.steamstatic.com/");
    if hash.iter().all(|&b| b == 0) {
        // Steam's explicit "no custom avatar" is distinct from an absent field.
        value.push_str("fef49e7fa7e1997310d705b2a6158ff8dc1cdfeb");
    } else {
        for b in hash {
            write!(value, "{b:02x}").ok()?;
        }
    }
    value.push_str("_medium.jpg");
    Some(value)
}

#[derive(Default)]
pub(super) struct Photos {
    requested: HashMap<u64, String>,
    pending: VecDeque<Request>,
    running: bool,
    probing: bool,
}

impl Photos {
    pub(super) fn queue(&mut self, id: u64, url: &str) {
        if url.is_empty() || self.requested.get(&id).is_some_and(|u| u == url) {
            return;
        }
        self.requested.insert(id, url.to_owned());
        self.pending.push_back((id, url.to_owned()));
    }

    pub(super) fn retain(&mut self, owner: Option<u64>, members: &HashSet<u64>) {
        self.requested
            .retain(|id, _| owner == Some(*id) || members.contains(id));
        self.pending
            .retain(|(id, url)| self.requested.get(id) == Some(url));
    }

    fn next(&mut self) -> Option<Request> {
        while let Some((id, url)) = self.pending.pop_front() {
            if self.requested.get(&id) == Some(&url) {
                return Some((id, url));
            }
        }
        None
    }
}

impl Steam {
    fn needs_profile(&self, id: u64) -> bool {
        self.id != Some(id)
            && self.members.contains(&id)
            && dash_cm::is_person(id)
            && self.people.get(&id).is_none_or(|f| {
                f.name.trim().is_empty() || (f.photo_url.is_empty() && f.avatar.is_empty())
            })
    }

    fn accept_avatar(&mut self, (id, url, photo): Photo) -> Option<PathBuf> {
        if self.photos.requested.get(&id) != Some(&url) {
            return None;
        }
        let Some(path) = photo else {
            // A transient CDN error must not suppress the next request.
            self.photos.requested.remove(&id);
            return None;
        };
        if self.id == Some(id) {
            self.avatar = Some(path.clone());
        } else {
            // The contact's loaded path now provides deduplication. Retaining
            // the completed URL would suppress a return to it after an inactive
            // account saw two consecutive avatar changes.
            self.photos.requested.remove(&id);
            let f = self.people.get_mut(&id)?;
            if !self.members.contains(&id) || f.photo_url != url {
                return None;
            }
            f.avatar = path.to_string_lossy().into_owned();
        }
        Some(path)
    }

    // One queue per signed-in session. A slow URL cannot block publication
    // of ready photos or hold up all following batches.
    pub(super) fn load_avatars(&mut self, cx: &mut Cx) {
        if self.photos.running || self.photos.pending.is_empty() || cfg!(test) {
            return;
        }
        let (Some(rt), Some(owner)) = (service(), self.id) else {
            return;
        };
        let (slot, epoch) = (self.generation, self.social_epoch);
        self.photos.running = true;
        cx.spawn(async move |weak, cx| {
            let mut workers = FuturesUnordered::new();
            let mut result: Option<Photo> = None;
            while weak
                .update(cx, |app, cx| {
                    let active = app.rt.steam.generation == slot;
                    let account = if active {
                        &mut app.rt.steam
                    } else if let Some(s) = app
                        .rt
                        .accounts
                        .steam
                        .iter_mut()
                        .find(|s| s.generation == slot)
                    {
                        s
                    } else {
                        return false;
                    };
                    if account.id != Some(owner) || account.social_epoch != epoch {
                        return false;
                    }
                    if let Some(photo) = result.take() {
                        let id = photo.0;
                        if let Some(path) = account.accept_avatar(photo) {
                            if active && app.rt.user == owner {
                                if id == owner {
                                    app.rt.avatar = Some(path);
                                } else if let Some(row) = app
                                    .rt
                                    .contacts
                                    .iter_mut()
                                    .find(|f| f.id == id && f.store == Store::Steam)
                                {
                                    row.avatar = path.to_string_lossy().into_owned();
                                }
                                cx.notify();
                            }
                        }
                    }
                    while workers.len() < LANES {
                        let Some((id, url)) = account.photos.next() else {
                            break;
                        };
                        if !active && id != owner {
                            account.photos.requested.remove(&id);
                            continue;
                        }
                        workers.push(rt.spawn_blocking(move || {
                            let path = network::steam_avatar_cache(&url);
                            (id, url, path)
                        }));
                    }
                    account.photos.running = !workers.is_empty();
                    account.photos.running
                })
                .unwrap_or(false)
            {
                result = workers.next().await.and_then(Result::ok);
            }
        })
        .detach();
    }

    // An inactive account still receives hashes. Consume those immediately
    // when selected. Give CM time to deliver its regular persona packets,
    // then request only missing names or hashes through the current CM connection.
    pub(crate) fn refresh_avatars(&mut self, cx: &mut Cx) {
        for f in self.people.values().filter(|f| f.avatar.is_empty()) {
            self.photos.queue(f.id, &f.photo_url);
        }
        self.load_avatars(cx);
        if self.members.is_empty() || self.photos.probing || cfg!(test) {
            return;
        }
        let (Some(owner), Some(api), Some(rt)) = (self.id, self.discovery.clone(), service())
        else {
            return;
        };
        let (slot, epoch) = (self.generation, self.social_epoch);
        self.photos.probing = true;
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let current =
                |s: &Steam| s.id == Some(owner) && s.generation == slot && s.social_epoch == epoch;
            let mut rows: Vec<dash_cm::profile_people::Person> = vec![];
            let mut candidates = None;
            let mut failed = false;
            while let Ok(Some(ids)) = weak.update(cx, |app, cx| {
                let s = &mut app.rt.steam;
                if !current(s) {
                    if let Some(old) = app.rt.accounts.steam.iter_mut().find(|s| current(s)) {
                        old.photos.probing = false;
                    }
                    return None;
                }
                let mut names_changed = false;
                for p in rows.drain(..) {
                    names_changed |= s.fill_missing_profile(p);
                }
                s.load_avatars(cx);
                let ids: Vec<_> = candidates
                    .get_or_insert_with(|| s.members.iter().copied().collect::<Vec<_>>().into_iter())
                    .by_ref()
                    .filter(|&id| s.needs_profile(id))
                    .take(32)
                    .collect();
                let finished = failed || ids.is_empty();
                if finished {
                    s.photos.probing = false;
                }
                if names_changed {
                    app.sync_cm_contacts();
                    cx.notify();
                }
                (!finished).then_some(ids)
            }) {
                let api = api.clone();
                match rt
                    .spawn(async move { api.profile_people(owner, &ids).await })
                    .await
                {
                    Ok(Ok(reply)) => rows = reply,
                    _ => failed = true,
                }
            }
        })
        .detach();
    }

    // profile_people validates public rows against the requested IDs. Recheck
    // membership and both fields independently after the asynchronous read.
    // Only a new name requires republishing the directory before photo delivery.
    fn fill_missing_profile(&mut self, p: dash_cm::profile_people::Person) -> bool {
        if !self.needs_profile(p.id) || !dash_cm::persona::valid_name(&p.name) {
            return false;
        }
        let f = self
            .people
            .entry(p.id)
            .or_insert_with(|| roster_contact(p.id));
        let missing_name = f.name.trim().is_empty();
        if missing_name {
            f.name = p.name;
        }
        if !p.avatar.is_empty() && f.photo_url.is_empty() && f.avatar.is_empty() {
            self.photos.queue(p.id, &p.avatar);
            f.photo_url = p.avatar;
        }
        missing_name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{runtime::Runtime, Launcher};
    use ::core::prelude::v1::test;
    use dash_cm::profile_people::Person;
    use gpui::{prelude::*, TestAppContext};
    use std::time::Instant;
    use steam_cm_protocol::{friends, FriendsEvent, PersonaState};

    const OWNER: u64 = 76561198000000001;
    const FRIEND: u64 = OWNER + 1;

    #[::core::prelude::v1::test]
    fn cm_requests_presence_for_every_friend_and_handles_default_avatar() {
        let ids = (FRIEND..FRIEND + 231).collect::<Vec<_>>();
        for batch in ids.chunks(100) {
            let (_, query) =
                friends::build_request_friend_data(&Default::default(), batch.to_vec());
            assert_ne!(query.persona_state_requested.unwrap() & 16, 0);
            assert_eq!(query.friends, batch);
        }
        assert!(url(&[1; 19]).is_none());
        assert!(url(&[1; 21]).is_none());
        assert!(url(&[0; 20])
            .unwrap()
            .ends_with("fef49e7fa7e1997310d705b2a6158ff8dc1cdfeb_medium.jpg"));
        assert!(url(&[0xab; 20])
            .unwrap()
            .ends_with(&format!("{}_medium.jpg", "ab".repeat(20))));
    }

    #[gpui::test]
    fn offline_avatar_queue_survives_partial_personas_and_friend_readdition(
        cx: &mut TestAppContext,
    ) {
        use crate::accounts::Event;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.rt.steam.id = Some(OWNER);
            a.rt.user = OWNER;
            let slot = a.rt.steam.generation;
            let roster = |n: u64| {
                Event::Data(
                    FriendsEvent::FriendsList(
                        (FRIEND..FRIEND + n)
                            .map(|steamid| friends::Friend {
                                steamid,
                                relationship: 3,
                            })
                            .collect(),
                    ),
                    Instant::now(),
                )
            };
            let personas = |n: u64, hash: Option<u8>| {
                Event::Data(
                    FriendsEvent::PersonaStates(
                        (FRIEND..FRIEND + n)
                            .map(|steamid| friends::Persona {
                                steamid,
                                name: "Alex".into(),
                                state: Some(PersonaState::Offline),
                                game_app_id: None,
                                game_name: None,
                                game_fields_present: false,
                                avatar_hash: hash.map(|byte| vec![byte; 20]),
                            })
                            .collect(),
                    ),
                    Instant::now(),
                )
            };
            a.steam_event(slot, roster(231), cx);
            a.steam_event(slot, personas(231, Some(5)), cx);
            a.steam_event(slot, personas(231, None), cx);
            assert_eq!(a.rt.steam.photos.pending.len(), 231);
            let (id, first) = a.rt.steam.photos.next().unwrap();
            a.steam_event(slot, personas(1, Some(6)), cx);
            assert!(a
                .rt
                .steam
                .accept_avatar((id, first, Some("old.img".into())))
                .is_none());
            assert_eq!(a.rt.steam.people[&FRIEND].photo_url, url(&[6; 20]).unwrap());
            a.steam_event(slot, roster(0), cx);
            assert!(a.rt.steam.photos.next().is_none());
            a.steam_event(slot, roster(1), cx);
            a.steam_event(slot, personas(1, Some(6)), cx);
            let (id, src) = a.rt.steam.photos.next().unwrap();
            assert!(a.rt.steam.accept_avatar((id, src, None)).is_none());
            a.steam_event(slot, personas(1, None), cx);
            let (id, src) = a.rt.steam.photos.next().unwrap();
            a.rt.steam
                .accept_avatar((id, src, Some("new.img".into())))
                .unwrap();
            a.sync_cm_contacts();
            let contact =
                a.rt.contacts
                    .iter()
                    .find(|f| f.id == FRIEND && f.store == Store::Steam)
                    .unwrap();
            assert_eq!(a.rt.contact_avatar(contact), "new.img");

            // While another account is active, a friend changes A -> B -> A.
            // The completed request for A cannot stand in for the cleared path.
            let previous = std::mem::take(&mut a.rt.steam);
            a.rt.steam.generation = slot.wrapping_add(1);
            a.rt.accounts.steam.push(previous);
            a.steam_event(slot, personas(1, Some(7)), cx);
            a.steam_event(slot, personas(1, Some(6)), cx);
            a.rt.steam = a.rt.accounts.steam.pop().unwrap();
            assert!(a.rt.steam.people[&FRIEND].avatar.is_empty());
            a.rt.steam.refresh_avatars(cx);
            assert_eq!(a.rt.steam.photos.next(), Some((FRIEND, url(&[6; 20]).unwrap())));
            assert!(a.rt.steam.photos.next().is_none());
        });
    }

    #[gpui::test]
    fn public_name_republishes_missing_personas_without_guessing_presence(cx: &mut TestAppContext) {
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            a.rt.user = OWNER;
            let s = &mut a.rt.steam;
            s.id = Some(OWNER);
            s.members.extend([FRIEND, FRIEND + 1]);
            let mut unnamed = roster_contact(FRIEND);
            unnamed.availability = Availability::Away;
            unnamed.photo_url = url(&[9; 20]).unwrap();
            s.people.insert(FRIEND, unnamed);
            assert!(s.needs_profile(FRIEND));
            assert!(s.needs_profile(FRIEND + 1));
            assert!(s.fill_missing_profile(Person {
                id: FRIEND,
                name: "Ada".into(),
                avatar: url(&[3; 20]).unwrap(),
            }));
            assert_eq!(s.people[&FRIEND].photo_url, url(&[9; 20]).unwrap());
            assert!(s.photos.next().is_none());
            assert!(s.fill_missing_profile(Person {
                id: FRIEND + 1,
                name: "Lin".into(),
                avatar: String::new(),
            }));
            a.sync_cm_contacts();
            let contacts: Vec<_> = a.rt.contacts.iter().filter(|f| f.store == Store::Steam).collect();
            assert_eq!(contacts.len(), 2);
            assert_eq!(contacts[0].name, "Ada");
            assert_eq!(contacts[0].availability, Availability::Away);
            assert_eq!(contacts[1].name, "Lin");
            assert_eq!(contacts[1].availability, Availability::Unknown);
            assert!(!contacts[1].playing());
        });
    }

    #[test]
    fn late_profile_does_not_restore_removed_members_or_overwrite_a_persona_name() {
        let mut s = Steam::default();
        s.id = Some(OWNER);
        s.members.extend([FRIEND, OWNER, 42]);
        let profile = |id| Person {
            id,
            name: "Public".into(),
            avatar: url(&[1; 20]).unwrap(),
        };
        assert!(s.needs_profile(FRIEND));
        s.members.remove(&FRIEND);
        for id in [FRIEND, OWNER, 42] {
            assert!(!s.fill_missing_profile(profile(id)));
        }
        assert!(s.people.is_empty());
        assert!(s.photos.next().is_none());
        s.members.insert(FRIEND);
        let mut current = roster_contact(FRIEND);
        current.name = "Fresh".into();
        s.people.insert(FRIEND, current);
        assert!(!s.fill_missing_profile(profile(FRIEND)));
        assert_eq!(s.people[&FRIEND].name, "Fresh");
        assert_eq!(s.photos.next(), Some((FRIEND, url(&[1; 20]).unwrap())));
        assert!(!s.needs_profile(FRIEND));
    }

    #[::core::prelude::v1::test]
    fn profile_avatars_cannot_override_newer_hashes_or_removed_friends() {
        let mut steam = Steam::default();
        let mut person = Runtime::preview().contacts.remove(0);
        person.id = FRIEND;
        person.store = Store::Steam;
        person.avatar.clear();
        person.photo_url.clear();
        steam.people.insert(FRIEND, person);
        let profile = |n| Person {
            id: FRIEND,
            avatar: url(&[n; 20]).unwrap(),
            name: "Other".into(),
        };
        steam.fill_missing_profile(profile(1));
        assert!(steam.photos.next().is_none());
        steam.members.insert(FRIEND);
        steam.fill_missing_profile(profile(2));
        steam.fill_missing_profile(profile(3));
        assert_eq!(steam.photos.next(), Some((FRIEND, url(&[2; 20]).unwrap())));
        assert!(steam.photos.next().is_none());
    }
}
