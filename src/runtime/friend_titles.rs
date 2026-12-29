//! A live Steam persona may only include the app ID. Resolve those IDs in
//! batches, independently of friend identity, avatars and the private library.
use super::{Contact, Cx, Duration, HashMap, HashSet, Instant, Launcher, Store};
use crate::profile::titles;

const CAPACITY: usize = 4096;
const RETRY: Duration = Duration::from_secs(10 * 60);
const FRESH: Duration = Duration::from_secs(3 * 24 * 60 * 60);

#[derive(Default)]
pub(super) struct Cache {
    busy: bool,
    entries: HashMap<u32, (Instant, Option<String>)>,
}

fn missing(f: &Contact) -> bool {
    f.store == Store::Steam && f.app != 0 && f.playing() && f.game.trim().is_empty()
}

impl Cache {
    // CM replaces the displayed roster even on avatar-only updates. Reapply
    // public names to the current rows, never by slot or to a different game.
    pub(super) fn fill(&self, contacts: &mut [Contact]) -> bool {
        let mut changed = false;
        let now = Instant::now();
        for f in contacts.iter_mut().filter(|f| missing(f)) {
            if let Some((until, Some(title))) = self.entries.get(&f.app) {
                if *until <= now {
                    continue;
                }
                f.game.clone_from(title);
                changed = true;
            }
        }
        changed
    }

    fn remember(&mut self, apps: Vec<u32>, mut names: HashMap<u32, String>, now: Instant) {
        for id in apps {
            let title = names.remove(&id);
            let expires = now + if title.is_some() { FRESH } else { RETRY };
            self.entries.insert(id, (expires, title));
        }
    }
}

impl Launcher {
    fn missing_friend_apps(&mut self, now: Instant) -> Vec<u32> {
        if self.demo || self.rt.user == 0 || !self.rt.live {
            return vec![];
        }
        self.rt
            .friend_titles
            .entries
            .retain(|_, (until, _)| *until > now);
        let cached = &self.rt.friend_titles.entries;
        let mut apps: HashSet<_> = self
            .rt
            .contacts
            .iter()
            .filter(|f| missing(f) && !cached.contains_key(&f.app) && !self.blocked(f.app, ""))
            .map(|f| f.app)
            .collect();
        if !apps.is_empty() {
            for g in &self.games {
                if !g.title.trim().is_empty() {
                    apps.remove(&g.steam);
                    if apps.is_empty() {
                        break;
                    }
                }
            }
        }
        let limit = titles::LIMIT.min(CAPACITY.saturating_sub(cached.len()));
        apps.into_iter().take(limit).collect()
    }

    pub(crate) fn resolve_friend_titles(&mut self, cx: &mut Cx) {
        if self.rt.friend_titles.busy || self.missing_friend_apps(Instant::now()).is_empty() {
            return;
        }
        self.rt.friend_titles.busy = true;
        cx.spawn(async move |weak, cx| {
            // Merge a burst of personas. Recheck live presence after each wait
            // so that no queued friend list survives a logout or game change.
            let mut delay = Duration::from_millis(250);
            loop {
                cx.background_executor().timer(delay).await;
                let Ok(apps) = weak.update(cx, |app, _| {
                    let apps = app.missing_friend_apps(Instant::now());
                    app.rt.friend_titles.busy = !apps.is_empty();
                    apps
                }) else {
                    break;
                };
                if apps.is_empty() {
                    break;
                }
                let (apps, names) = cx
                    .background_executor()
                    .spawn(async move {
                        let names = titles::fetch(&apps);
                        (apps, names)
                    })
                    .await;
                if weak
                    .update(cx, |app, cx| {
                        app.rt.friend_titles.remember(apps, names, Instant::now());
                        if app.rt.live
                            && app.rt.user != 0
                            && app.rt.friend_titles.fill(&mut app.rt.contacts)
                        {
                            app.add_contact_games();
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                delay = Duration::from_secs(3);
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{runtime::Runtime, Availability};
    use gpui::{AppContext, TestAppContext};

    fn playing(id: u32) -> Contact {
        let mut f = Runtime::preview().contacts.remove(0);
        f.store = Store::Steam;
        f.app = id;
        f.game.clear();
        f.detail.clear();
        f.availability = Availability::Online;
        f
    }

    #[gpui::test]
    fn only_query_missing_live_public_steam_apps_once(cx: &mut TestAppContext) {
        let now = Instant::now();
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), now));
        entity.update(cx, |a, _| {
            let mut epic = playing(20);
            epic.store = Store::Epic;
            let mut private = playing(30);
            private.availability = Availability::Private;
            let mut named = playing(40);
            named.game = "From persona".into();
            a.games.truncate(1);
            a.games[0].steam = 50;
            a.rt.blocked_apps.insert(60);
            a.rt.contacts = vec![
                playing(10),
                playing(10),
                epic,
                private,
                named,
                playing(50),
                playing(60),
            ];
            a.demo = false;
            a.rt.live = true;
            assert!(a.missing_friend_apps(now).is_empty());
            a.rt.user = 1;
            a.rt.live = false;
            assert!(a.missing_friend_apps(now).is_empty());
            a.rt.live = true;
            assert_eq!(a.missing_friend_apps(now), [10]);
            assert_eq!(a.contact_status(0).0, "В игре");
            a.rt.friend_titles.remember(vec![10], HashMap::new(), now);
            assert!(a.missing_friend_apps(now).is_empty());
            assert_eq!(a.missing_friend_apps(now + RETRY), [10]);
            a.rt.contacts.extend((100..200).map(playing));
            assert_eq!(a.missing_friend_apps(now + RETRY).len(), titles::LIMIT);
        });
    }

    #[gpui::test]
    fn resolved_names_follow_current_presence_and_survive_roster_replacement(
        cx: &mut TestAppContext,
    ) {
        let now = Instant::now();
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), now));
        entity.update(cx, |a, _| {
            a.games.clear();
            let mut named = playing(10);
            named.game = "Provided name".into();
            let mut old = playing(10);
            old.clear_presence();
            a.rt.contacts = vec![playing(11), playing(10), named, old];
            a.rt.friend_titles
                .remember(vec![10], HashMap::from([(10, "New title".into())]), now);
            a.add_contact_games();
            assert_eq!(a.contact_status(0).0, "В игре");
            assert_eq!(a.contact_status(1).0, "В игре · New title");
            assert_eq!(a.rt.contacts[2].game, "Provided name");
            assert!(a.rt.contacts[3].game.is_empty());
            assert_eq!(a.games.len(), 1);
            assert!(!a.games[0].owned);
            assert!(!a.rt.friend_titles.fill(&mut a.rt.contacts));
            a.replace_contacts(Store::Steam, vec![playing(10)]);
            a.add_contact_games();
            assert_eq!(a.rt.contacts[0].game, "New title");
            assert_eq!(a.games.len(), 1);
            a.rt.blocked_apps.insert(10);
            assert_eq!(a.contact_status(0).0, Availability::Online.label());
        });
    }
}
