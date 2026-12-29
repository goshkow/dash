//! An unopened DM can become active without a messenger window. Keep a
//! single text-free page while notifications and automatic loading are on.
//! A changed cursor only schedules a read. Membership, policy, signatures
//! and the exact conversation are checked again before an alert is accepted.
use super::*;

pub(super) struct Scope {
    owner: String,
    revision: u64,
    generation: (u64, u64),
    api: Weak<EpicGames>,
}

impl Scope {
    pub(super) fn new(app: &Launcher) -> Option<Self> {
        let rt = &app.rt;
        Some(Self {
            owner: rt.egs.id.clone(),
            revision: rt.messenger.epic_background.revision,
            generation: (rt.profile_key, rt.egs.generation),
            api: Arc::downgrade(rt.egs.session.as_ref()?),
        })
    }

    pub(super) fn current(&self, app: &Launcher) -> bool {
        let rt = &app.rt;
        self.revision == rt.messenger.epic_background.revision
            && self.generation == (rt.profile_key, rt.egs.generation)
            && self.owner == rt.egs.id
            && rt
                .egs
                .session
                .as_ref()
                .is_some_and(|s| self.api.as_ptr() == Arc::as_ptr(s))
    }
}

pub(super) struct Snapshot {
    pub(super) scope: Scope,
    at: u64,
    heads: Vec<epic_chat::Head>,
}

impl Launcher {
    pub(super) fn discover_epic_chats(&self) -> bool {
        let rt = &self.rt;
        !self.demo
            && !rt.epic_live
            && self.epic_poll_enabled()
            && rt.prefs.epic_chat_autoload()
            && rt.egs.friends
            && rt.egs.session.is_some()
            && !rt.egs.id.is_empty()
            && !rt.egs.social.contacts.is_empty()
            && rt.profile_key == rt.selected_profile_key()
            && !rt
                .messenger
                .epic_background
                .denied
                .as_ref()
                .is_some_and(|s| s.current(self))
    }

    // The initial snapshot is silent, including after a long offline interval.
    // Never enumerate histories on startup, even if all twenty chats are new.
    pub(super) fn new_epic_activity(
        &mut self,
        scope: Scope,
        mut heads: Vec<epic_chat::Head>,
        at: u64,
        now: Instant,
    ) -> Vec<(Peer, Instant, String)> {
        let mut due = Vec::new();
        if !scope.current(self) || !self.discover_epic_chats() {
            return due;
        }
        let peer_id = |h: &epic_chat::Head| {
            (
                Store::Epic,
                crate::accounts::epic_social::contact_id(&h.account),
            )
        };
        heads.retain(|head| friend(self, peer_id(head)) == Some(head.account.as_str()));
        let previous = self.rt.messenger.epic_background.page.take();
        if let Some(old) = previous.filter(|old| old.scope.current(self) && at >= old.at) {
            let recent = at - old.at <= 120;
            let watched: Vec<Peer> = watched_chats(self.recent_epic_chats(now))
                .into_iter()
                .map(|(p, _)| *p)
                .collect();
            for head in &heads {
                let peer = peer_id(head);
                let before = old.heads.iter().find(|h| h.account == head.account);
                // A re-created room does not inherit notifications or history.
                let state = &mut self.rt.messenger;
                if let Some(prior) = before.filter(|h| h.conversation != head.conversation) {
                    if state
                        .epic_alerts
                        .get(&peer)
                        .is_some_and(|b| b.conversation.as_ref() == Some(&prior.conversation))
                    {
                        state.epic_alerts.remove(&peer);
                        state.alerts.retain(|p| *p != peer);
                        state.unread.remove(&peer);
                    }
                    continue;
                }
                let current = state.epic_alerts.get(&peer);
                if watched.contains(&peer) || current.is_some_and(|b| b.poll.is_some()) {
                    continue;
                }
                let retry = current.is_some_and(|b| {
                    b.discovering(now) && b.conversation.as_ref() == Some(&head.conversation)
                });
                if (!recent || before == Some(head)) && !retry {
                    continue;
                }
                let b = state.epic_alerts.entry(peer).or_default();
                if b.scope != scope.generation
                    || b.account != head.account
                    || !b.session.ptr_eq(&scope.api)
                    || b.owner != scope.owner
                    || b.conversation
                        .as_ref()
                        .is_some_and(|id| id != &head.conversation)
                {
                    state.unread.remove(&peer);
                    state.alerts.retain(|p| *p != peer);
                    *b = Inbox {
                        scope: scope.generation,
                        owner: scope.owner.clone(),
                        account: head.account.clone(),
                        session: scope.api.clone(),
                        ..Default::default()
                    };
                }
                if !retry {
                    b.conversation = Some(head.conversation.clone());
                    b.newest = b.newest.max(old.at);
                    b.opened = None;
                    b.activity = None;
                    b.failures = 0;
                    b.checked = now.checked_sub(INTERVAL);
                    b.discovered = Some(now);
                }
                if b.due(now) && b.discovering(now) {
                    if let Some(stamp) = b.checked {
                        due.push((peer, stamp, head.activity.clone()));
                    }
                }
            }
        }
        self.rt.messenger.epic_background.page = Some(Snapshot { scope, at, heads });
        due
    }
}
