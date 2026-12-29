use super::{Action, Cx, Launcher, Store, D};
use crate::{model::Contact, P};

/// Keep navigation bound to the contact and account even when the roster is resorted.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct FriendVisit {
    peer: (Store, u64),
    profile: u64,
    owner: u64,
    generation: u64,
    eos: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum FriendRoute {
    Profile,
    Chat,
    Menu,
}

impl Launcher {
    fn friend_visit(&self, i: usize) -> FriendVisit {
        let peer = self.peer(i);
        FriendVisit {
            peer,
            profile: self.rt.profile_key,
            owner: match peer.0 {
                Store::Steam => self.rt.steam.id.unwrap_or_default(),
                Store::Epic => crate::library::epic_profile_key(&self.rt.egs.id),
                Store::Local => 0,
            },
            generation: self.request_generation(peer.0),
            eos: peer.0 == Store::Epic && self.rt.epic_live,
        }
    }

    fn resolve_friend_visit(&self, visit: FriendVisit) -> Option<usize> {
        let i = self.peer_index(visit.peer)?;
        (self.friend_visit(i) == visit).then_some(i)
    }

    pub(crate) fn friend_action(&self, i: usize, route: FriendRoute) -> Action {
        Action::Friend(self.friend_visit(i), route)
    }

    pub(super) fn friend_route(&mut self, visit: FriendVisit, route: FriendRoute, cx: &mut Cx) {
        if self.popup != D::None {
            return;
        }
        let Some(i) = self.resolve_friend_visit(visit) else {
            return;
        };
        match route {
            FriendRoute::Profile if self.open_friend_profile(i, cx) => {}
            FriendRoute::Profile | FriendRoute::Menu => {
                self.editing = false;
                self.popup = D::Friend(i);
            }
            FriendRoute::Chat => self.open_messenger(visit.peer.0, visit.peer.1, cx),
        }
    }

    pub(crate) fn open_friend_profile(&mut self, i: usize, cx: &mut Cx) -> bool {
        let Some(friend) = self.rt.contacts.get(i) else {
            return false;
        };
        match friend.store {
            Store::Steam if dash_cm::is_person(friend.id) => self.show_steam_profile(friend.id),
            // A linked Steam account is a separate, optional navigation target.
            Store::Epic => self.goto(P::EpicFriend(self.friend_visit(i))),
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(crate) fn epic_friend_index(&self) -> Option<usize> {
        let P::EpicFriend(visit) = self.page else {
            return None;
        };
        if visit.peer.0 != Store::Epic {
            return None;
        }
        self.resolve_friend_visit(visit)
    }

    pub(super) fn epic_friend_subject(&self, id: u64) -> Option<&Contact> {
        let i = match self.popup {
            D::Friend(i) => i,
            D::None => self.epic_friend_index()?,
            _ => return None,
        };
        self.rt
            .contacts
            .get(i)
            .filter(|f| f.id == id && f.store == Store::Epic)
    }
}
