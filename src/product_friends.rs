//! Short-lived, in-memory Steam product interest. A contact index is only
//! valid for the current frame, so the cache holds Steam IDs instead.
use super::*;
use dash_cm::{discovery::Discovery, interest::Interest, Relation};
use std::{collections::VecDeque, time::Duration};

const LIMIT: usize = 16;
const FRESH: Duration = Duration::from_secs(180);
const RETRY: Duration = Duration::from_secs(60);

struct Entry {
    app: u32,
    started: Instant,
    groups: Option<Interest>,
}

#[derive(Default)]
pub(crate) struct State {
    session: Option<Discovery>,
    generation: u64,
    recent: VecDeque<Entry>,
}

impl State {
    fn current(&self, generation: u64, session: &Discovery) -> bool {
        self.generation == generation
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.same_session(session))
    }

    fn reserve(&mut self, app: u32, now: Instant) -> bool {
        self.recent.retain(|entry| {
            let ttl = if entry.groups.is_some() { FRESH } else { RETRY };
            now.duration_since(entry.started) < ttl
        });
        if self.recent.iter().any(|entry| entry.app == app) {
            return false;
        }
        if self.recent.len() == LIMIT {
            self.recent.pop_front();
        }
        self.recent.push_back(Entry {
            app,
            started: now,
            groups: None,
        });
        true
    }

    fn publish(&mut self, app: u32, started: Instant, groups: Interest) -> bool {
        let Some(row) = self
            .recent
            .iter_mut()
            .find(|e| e.app == app && e.started == started)
        else {
            return false;
        };
        row.groups = Some(groups);
        true
    }
}

fn indices(
    contacts: &[Contact],
    groups: &Interest,
    current: impl Fn(u64) -> bool,
) -> (Vec<usize>, Vec<usize>) {
    let (mut owners, mut wishlist) = (Vec::new(), Vec::new());
    for (i, person) in contacts.iter().enumerate() {
        if person.store != Store::Steam || person.availability == Availability::Private {
            continue;
        }
        if groups.owners.contains(&person.id) {
            if current(person.id) {
                owners.push(i);
            }
        } else if groups.wishlist.contains(&person.id) && current(person.id) {
            wishlist.push(i);
        }
    }
    (owners, wishlist)
}

impl Launcher {
    fn product_friend_session(&self) -> Option<&Discovery> {
        let steam = &self.rt.steam;
        if self.rt.loading
            || !self.region.includes(Store::Steam)
            || !self.social_connected(Store::Steam)
            || steam.id != Some(self.rt.user)
            || self.rt.profile_key != self.rt.user
        {
            return None;
        }
        steam.discovery.as_ref()
    }

    pub(crate) fn product_friends(&self, app: u32) -> (Vec<usize>, Vec<usize>) {
        let state = &self.rt.product_friends;
        let steam = &self.rt.steam;
        let Some(social) = steam.social.as_ref() else {
            return Default::default();
        };
        if !self
            .product_friend_session()
            .is_some_and(|s| state.current(steam.generation, s))
        {
            return Default::default();
        }
        let Some(groups) = state
            .recent
            .iter()
            .find(|e| e.app == app && e.started.elapsed() < FRESH)
            .and_then(|e| e.groups.as_ref())
        else {
            return Default::default();
        };
        indices(&self.rt.contacts, groups, |id| {
            steam.people.contains_key(&id) && social.relation(id) == Some(Relation::Friend)
        })
    }

    pub(crate) fn refresh_product_friends(&mut self, app: u32, cx: &mut Cx) {
        let Some(session) = self.product_friend_session().cloned() else {
            self.rt.product_friends = State::default();
            return;
        };
        let generation = self.rt.steam.generation;
        if !self.rt.product_friends.current(generation, &session) {
            self.rt.product_friends = State {
                session: Some(session.clone()),
                generation,
                ..Default::default()
            };
        }
        let P::Game(i) = self.page else { return };
        if matches!(app, 0 | u32::MAX)
            || !self.on_store_product(i)
            || self.stores(i).0 != app
            || self.hidden(&self.games[i])
            || self.rt.prefs.private.contains(&self.games[i].uid)
            || self.rt.steam.people.is_empty()
        {
            return;
        }
        let started = Instant::now();
        if !self.rt.product_friends.reserve(app, started) {
            return;
        }
        let Some(service) = accounts::service() else {
            return;
        };
        let owner = self.rt.user;
        let request = session.clone();
        let job = service.spawn(async move { request.interest(owner, app).await });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(mut groups)) = job.await else {
                return;
            };
            let _ = weak.update(cx, |launcher, cx| {
                let steam = &launcher.rt.steam;
                let Some(social) = steam.social.as_ref() else {
                    return;
                };
                if owner != launcher.rt.user
                    || generation != steam.generation
                    || !launcher
                        .product_friend_session()
                        .is_some_and(|s| s.same_session(&session))
                    || !launcher.rt.product_friends.current(generation, &session)
                {
                    return;
                }
                let friend = |&id: &u64| social.relation(id) == Some(Relation::Friend);
                groups.owners.retain(friend);
                groups.wishlist.retain(friend);
                if launcher.rt.product_friends.publish(app, started, groups) {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn requests_expire_without_replaying_or_publishing_old_results() {
        let mut state = State::default();
        let now = Instant::now();
        assert!(state.reserve(440, now));
        assert!(!state.reserve(440, now));
        assert!(state.reserve(440, now + RETRY));
        assert!(!state.publish(440, now, Interest::default()));
        assert!(state.publish(440, now + RETRY, Interest::default()));
        assert!(!state.reserve(440, now + RETRY + RETRY));
        assert!(state.reserve(440, now + RETRY + FRESH));
        for app in 1..=LIMIT as u32 {
            assert!(state.reserve(app, now + RETRY + FRESH));
        }
        assert_eq!(state.recent.len(), LIMIT);
        assert!(!state.publish(440, now + RETRY + FRESH, Interest::default()));
        state = State::default();
        assert!(!state.publish(1, now + RETRY + FRESH, Interest::default()));
    }

    #[core::prelude::v1::test]
    fn interest_follows_current_visible_steam_friends_after_reordering() {
        let mut person = crate::runtime::Runtime::preview().contacts.remove(0);
        person.store = Store::Steam;
        person.availability = Availability::Offline;
        let mut contacts: Vec<_> = (1..=5)
            .map(|id| Contact {
                id,
                ..person.clone()
            })
            .collect();
        contacts[1].store = Store::Epic;
        contacts[2].availability = Availability::Private;
        let groups = Interest {
            owners: [1, 2, 3, 4].into(),
            wishlist: [1, 5].into(),
        };
        let current = |id| id != 4;
        assert_eq!(indices(&contacts, &groups, current), (vec![0], vec![4]));
        contacts.reverse();
        assert_eq!(indices(&contacts, &groups, current), (vec![4], vec![0]));
    }
}
