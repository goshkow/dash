//! Personal Workshop data belongs to the primary Steam login and stays in memory.
use super::{page_allowed, workshop, Action, Cx, Entry, Launcher, Tab, P};
use crate::accounts;
use dash_cm::{
    wishlist::{Failure, Wishlist},
    workshop::Status,
};
use std::sync::atomic::{AtomicU64, Ordering};

// A confirmation belongs to exactly one prompt, even after a profile reset.
fn token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Subscription {
    #[default]
    Offline,
    Loading,
    Ready(bool),
    ReadOnly(bool),
    Confirm(bool),
    Saving(bool),
    Error(&'static str),
}

#[derive(Clone)]
struct Owner {
    id: u64,
    generation: u64,
    client: Option<Wishlist>,
}

impl Owner {
    fn current(&self, app: &Launcher) -> bool {
        app.workshop_owner().is_some_and(|steam| {
            steam.id == Some(self.id)
                && steam.generation == self.generation
                && match (&self.client, &steam.wishlist) {
                    (Some(a), Some(b)) => a.same_session(b),
                    (None, None) => app.demo,
                    _ => false,
                }
        })
    }
}

// Keep the write lock across Back, reopening the hub and changing games.
pub(crate) struct Pending {
    app: u32,
    id: u64,
    desired: bool,
    owner: Owner,
    ticket: u64,
}

#[derive(Default)]
pub(crate) struct Subscriptions {
    pub active: bool,
    pub page: usize,
    pub retry_page: usize,
    pub batch: Option<workshop::Batch>,
    pub busy: bool,
    pub error: Option<&'static str>,
    owner: Option<Owner>,
    ticket: u64,
    game: usize,
}

const OFFLINE: &str = "Соединение со Steam прервано";
const UNKNOWN: &str = "Не удалось проверить подписку в Steam";

fn reason(error: Failure) -> &'static str {
    match error {
        Failure::Disconnected => OFFLINE,
        Failure::Rejected(84) => "Слишком много запросов. Попробуйте позже",
        Failure::Rejected(_) => "Steam отклонил запрос",
        Failure::Unconfirmed => UNKNOWN,
    }
}

impl Launcher {
    pub(crate) fn workshop_owner(&self) -> Option<&accounts::Steam> {
        let rt = &self.rt;
        let steam = &rt.steam;
        (rt.user != 0
            && steam.id == Some(rt.user)
            && steam.connected()
            && !steam.busy
            && !rt.loading
            && !rt.login.active()
            && rt.selected_profile_key() == rt.profile_key
            && self.region.includes(crate::Store::Steam)
            && (steam.wishlist.is_some() || self.demo))
            .then_some(steam)
    }

    pub(crate) fn reconcile_workshop(&mut self) {
        let hub = &self.rt.community;
        let Some(owner) = &hub.subscriptions.owner else {
            return;
        };
        let app = hub.app;
        // Avoid searching the entire library per frame. A rescan may move
        // the game to a different index, so only the app ID is authoritative.
        let cached = hub.subscriptions.game;
        let game = if !owner.current(self) || self.rt.hidden_steam.contains(&app) {
            None
        } else if self
            .games
            .get(cached)
            .is_some_and(|g| self.stores(cached).0 == app && !self.hidden(g))
        {
            Some(cached)
        } else {
            self.community_game(app)
        };
        let Some(game) = game else {
            let hub = &mut self.rt.community;
            if hub.subscriptions.active && matches!(hub.doc.entry, Some(Entry::Workshop(_))) {
                hub.doc = Default::default();
                self.history.retain(|(p, _, _)| *p != P::Contribution(app));
                if self.page == P::Contribution(app) {
                    self.page = P::Community(app);
                    self.history.retain(|(p, _, _)| *p != P::Community(app));
                    self.scroll = 0.;
                    self.target = 0.;
                }
            }
            hub.doc.request = 0;
            hub.doc.status = Subscription::Offline;
            hub.subscriptions = Default::default();
            return;
        };
        if self.page == P::Community(app)
            && hub.doc.workshop.is_some()
            && !self
                .history
                .iter()
                .any(|(page, _, _)| *page == P::Contribution(app))
        {
            // The row may already have left My Subscriptions. Keep the write
            // lock in Runtime, but release this document and any personal data.
            self.rt.community.doc = Default::default();
        } else if self.page != P::Contribution(app) {
            if let Subscription::Confirm(desired) = hub.doc.status {
                self.rt.community.doc.status = Subscription::Ready(!desired);
            }
        }
        self.rt.community.subscriptions.game = game;
    }

    pub(crate) fn workshop_status(&self, id: u64) -> Subscription {
        let hub = &self.rt.community;
        if self.page != P::Contribution(hub.app)
            || hub.doc.entry != Some(Entry::Workshop(id))
            || self.workshop_owner().is_none()
        {
            return Subscription::Offline;
        }
        if let Some(pending) = &self.rt.workshop_pending {
            if pending.app == hub.app && pending.id == id && pending.owner.current(self) {
                return Subscription::Saving(pending.desired);
            }
            if matches!(
                hub.doc.status,
                Subscription::Ready(_) | Subscription::Confirm(_)
            ) {
                return Subscription::Error("Дождитесь завершения предыдущего запроса");
            }
        }
        if !hub
            .subscriptions
            .owner
            .as_ref()
            .is_some_and(|o| o.current(self))
            || hub.doc.status == Subscription::Offline
        {
            return Subscription::Error("Проверьте подписку для текущего аккаунта");
        }
        hub.doc.status
    }

    pub(crate) fn workshop_confirm(&self, id: u64, desired: bool) -> Action {
        Action::Confirm(id, desired, self.rt.community.doc.request)
    }

    pub(super) fn subscription_action(&mut self, action: Action, cx: &mut Cx) {
        let Some(steam) = self.workshop_owner() else {
            return;
        };
        let owner = Owner {
            id: self.rt.user,
            generation: steam.generation,
            client: steam.wishlist.clone(),
        };
        let hub = &self.rt.community;
        if let Action::Subscriptions(page) = action {
            let s = &hub.subscriptions;
            if self.page != P::Community(hub.app)
                || hub.tab != Tab::Workshop
                || s.busy
                || !page_allowed(s.page, page, s.batch.as_ref().is_some_and(|b| b.more))
            {
                return;
            }
            if !s.active {
                self.scroll = 0.;
                self.target = 0.;
            }
            self.fetch_subscriptions(owner, page, cx);
            return;
        }
        let Some(Entry::Workshop(id)) = hub.doc.entry else {
            return;
        };
        if self.page != P::Contribution(hub.app) || hub.workshop_item(id).is_none() {
            return;
        }
        let status = self.workshop_status(id);
        match action {
            Action::Change(key, desired)
                if key == id && status == Subscription::Ready(!desired) =>
            {
                self.rt.community.doc.status = Subscription::Confirm(desired);
                self.rt.community.doc.request = token();
            }
            Action::Cancel(key) if key == id => {
                if let Subscription::Confirm(desired) = status {
                    self.rt.community.doc.status = Subscription::Ready(!desired);
                }
            }
            Action::Confirm(key, desired, request)
                if key == id
                    && status == Subscription::Confirm(desired)
                    && request == hub.doc.request
                    && self.rt.workshop_pending.is_none() =>
            {
                self.request_subscription(owner, id, Some(desired), cx);
            }
            Action::Check(key)
                if key == id
                    && !matches!(status, Subscription::Loading | Subscription::Confirm(_)) =>
            {
                self.rt.community.subscriptions.owner = Some(owner.clone());
                if matches!(status, Subscription::Saving(_)) {
                    if let Some(p) = &self.rt.workshop_pending {
                        self.rt.community.doc.request = p.ticket;
                    }
                } else {
                    self.request_subscription(owner, id, None, cx);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn fetch_subscriptions(&mut self, owner: Owner, page: usize, cx: &mut Cx) {
        let app = self.rt.community.app;
        let s = &mut self.rt.community.subscriptions;
        let ticket = token();
        s.owner = Some(owner.clone());
        s.active = true;
        s.error = None;
        s.busy = true;
        s.ticket = ticket;
        s.retry_page = page;
        cx.notify();
        if self.demo || cfg!(test) {
            return;
        }
        let job = owner
            .client
            .zip(accounts::service())
            .map(|(client, service)| {
                service.spawn(async move {
                    let result = client.workshop_subscriptions(owner.id, app, page).await;
                    result.map_err(reason).and_then(workshop::subscriptions)
                })
            });
        cx.spawn(async move |weak, cx| {
            let answer = match job {
                Some(task) => task.await.unwrap_or(Err(OFFLINE)),
                None => Err(OFFLINE),
            };
            let _ = weak.update(cx, |a, cx| {
                a.finish_subscriptions(app, ticket, answer);
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_subscriptions(
        &mut self,
        app: u32,
        ticket: u64,
        answer: Result<workshop::Batch, &'static str>,
    ) {
        self.reconcile_workshop();
        let hub = &mut self.rt.community;
        let s = &mut hub.subscriptions;
        if hub.app != app || !s.busy || s.ticket != ticket {
            return;
        }
        let page = s.retry_page;
        s.busy = false;
        // The pager, scroll offset and content advance together, only on success.
        match answer {
            Err(error) => s.error = Some(error),
            Ok(batch) => {
                if page != s.page && self.page == P::Community(app) {
                    self.scroll = 0.;
                    self.target = 0.;
                }
                s.page = page;
                s.batch = Some(batch);
                s.error = None;
            }
        }
    }

    fn request_subscription(&mut self, owner: Owner, id: u64, change: Option<bool>, cx: &mut Cx) {
        let hub = &mut self.rt.community;
        let app = hub.app;
        let ticket = token();
        if let Some(desired) = change {
            self.rt.workshop_pending = Some(Pending {
                app,
                id,
                desired,
                owner: owner.clone(),
                ticket,
            });
        }
        hub.doc.status = Subscription::Loading;
        hub.doc.request = ticket;
        if self.demo || cfg!(test) {
            return;
        }
        let job = owner
            .client
            .zip(accounts::service())
            .map(|(client, service)| {
                service.spawn(async move {
                    match change {
                        Some(add) => client.workshop_set(owner.id, app, id, add).await,
                        None => client.workshop_status(owner.id, app, id).await,
                    }
                })
            });
        cx.spawn(async move |weak, cx| {
            let answer = match job {
                Some(task) => task.await.unwrap_or(Err(Failure::Disconnected)),
                None => Err(Failure::Disconnected),
            };
            let _ = weak.update(cx, |a, cx| {
                a.finish_subscription(app, id, ticket, answer, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_subscription(
        &mut self,
        app: u32,
        id: u64,
        ticket: u64,
        answer: Result<Status, Failure>,
        cx: &mut Cx,
    ) {
        self.reconcile_workshop();
        let write = self
            .rt
            .workshop_pending
            .take_if(|p| p.ticket == ticket && p.app == app && p.id == id);
        if self.rt.community.app != app || write.as_ref().is_some_and(|p| !p.owner.current(self)) {
            return;
        }
        let hub = &mut self.rt.community;
        let Some(owner) = hub.subscriptions.owner.clone() else {
            return;
        };
        let doc = &mut hub.doc;
        if doc.entry == Some(Entry::Workshop(id)) && ticket != 0 && doc.request == ticket {
            doc.request = 0;
            doc.status = match &answer {
                Err(e) => Subscription::Error(reason(*e)),
                Ok(s) if write.as_ref().is_some_and(|p| p.desired != s.subscribed) => {
                    Subscription::Error(UNKNOWN)
                }
                Ok(s) if !s.can_change => Subscription::ReadOnly(s.subscribed),
                Ok(s) => Subscription::Ready(s.subscribed),
            };
        } else if write.is_none() {
            return;
        }
        let s = &mut hub.subscriptions;
        if !s.active {
            return;
        }
        let mut page = s.page;
        let mut removed = false;
        if let (Ok(status), Some(batch)) = (&answer, &mut s.batch) {
            if !status.subscribed {
                let before = batch.rows.len();
                batch.rows.retain(|row| row.id != id);
                removed = batch.rows.len() < before;
                if removed && batch.rows.is_empty() && !batch.more {
                    page = page.saturating_sub(1);
                }
            }
        }
        if removed || write.is_some() {
            self.fetch_subscriptions(owner, page, cx);
        }
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview_subscriptions(&mut self, scene: &str, cx: &mut Cx) {
        let app = self.rt.community.app;
        let Some(i) = self.community_game(app) else {
            return;
        };
        self.sample_players(i, true, cx);
        let Some(batch) = self.rt.community.workshop.data() else {
            return;
        };
        if scene == "workshop-following" {
            let batch = batch.clone();
            self.community_action(app, Action::Subscriptions(0), cx);
            let ticket = self.rt.community.subscriptions.ticket;
            self.finish_subscriptions(app, ticket, Ok(batch));
            return;
        }
        let Some(id) = batch.rows.first().map(|row| row.id) else {
            return;
        };
        self.community_action(app, Action::Read(Entry::Workshop(id)), cx);
        let answer = if scene == "workshop-status-error" {
            Err(Failure::Unconfirmed)
        } else {
            Ok(Status {
                subscribed: scene == "workshop-subscribed",
                can_change: true,
            })
        };
        self.finish_subscription(app, id, self.rt.community.doc.request, answer, cx);
        self.rt.community.doc.body = super::Load::Ready(super::Body {
            text: vec![crate::article_data::Paragraph::Text(
                "Карта для тренировки точности и реакции.".into(),
            )],
            more: false,
        });
        if scene == "workshop-confirm" {
            self.community_action(app, Action::Change(id, true), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::community::{tests::sample_workshop, Load};
    use gpui::{AppContext, TestAppContext};

    fn setup(a: &mut Launcher, cx: &mut Cx, scene: &str) -> u32 {
        let i = a.index("cs2");
        a.community_open(i, false, cx);
        a.rt.community.tab = Tab::Workshop;
        a.rt.community.workshop = Load::Ready(sample_workshop(11, 3, true));
        a.preview_subscriptions(scene, cx);
        a.rt.community.app
    }

    fn status(subscribed: bool) -> Result<Status, Failure> {
        Ok(Status {
            subscribed,
            can_change: true,
        })
    }

    #[gpui::test]
    fn one_write_per_prompt_even_after_reopening(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let game = setup(a, cx, "workshop-confirm");
            let stale = a.workshop_confirm(11, true);
            a.community_action(game, Action::Cancel(11), cx);
            a.community_action(game, Action::Change(11, true), cx);
            a.community_action(game, stale, cx);
            a.community_action(game, a.workshop_confirm(11, false), cx);
            a.community_action(game, a.workshop_confirm(12, true), cx);
            assert!(a.rt.workshop_pending.is_none());
            assert_eq!(a.workshop_status(11), Subscription::Confirm(true));
            let confirm = a.workshop_confirm(11, true);
            a.community_action(game, confirm, cx);
            let write = a.rt.workshop_pending.as_ref().unwrap().ticket;
            a.go_back();
            a.community_open(a.index("cs2"), false, cx);
            a.rt.community.workshop = Load::Ready(sample_workshop(11, 1, false));
            a.community_action(game, Action::Read(Entry::Workshop(11)), cx);
            a.community_action(game, confirm, cx);
            assert_eq!(a.workshop_status(11), Subscription::Saving(true));
            assert_eq!(a.rt.workshop_pending.as_ref().unwrap().ticket, write);
            a.finish_subscription(game, 11, write, Err(Failure::Unconfirmed), cx);
            a.community_action(game, confirm, cx);
            assert!(a.rt.workshop_pending.is_none());
            assert_eq!(a.workshop_status(11), Subscription::Error(UNKNOWN));
            a.community_action(game, Action::Check(11), cx);
            let read = a.rt.community.doc.request;
            a.finish_subscription(game, 11, write, status(false), cx);
            assert_eq!(a.workshop_status(11), Subscription::Loading);
            a.finish_subscription(game, 11, read, status(true), cx);
            assert_eq!(a.workshop_status(11), Subscription::Ready(true));
        });
    }

    #[gpui::test]
    fn stale_confirmation_cannot_transfer_to_a_new_login_or_a_hidden_game(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let game = setup(a, cx, "workshop-confirm");
            let old = a.workshop_confirm(11, true);
            a.rt.steam.generation += 1;
            a.community_action(game, old, cx);
            assert!(a.rt.workshop_pending.is_none());
            a.community_action(game, Action::Check(11), cx);
            a.finish_subscription(
                game,
                11,
                a.rt.community.doc.request,
                Ok(Status {
                    subscribed: false,
                    can_change: false,
                }),
                cx,
            );
            a.community_action(game, Action::Change(11, true), cx);
            assert_eq!(a.workshop_status(11), Subscription::ReadOnly(false));
            a.community_action(game, Action::Check(11), cx);
            a.finish_subscription(game, 11, a.rt.community.doc.request, status(false), cx);
            a.community_action(game, Action::Change(11, true), cx);
            a.community_action(game, old, cx);
            assert!(a.rt.workshop_pending.is_none());
            a.rt.hidden_steam.insert(game);
            a.community_action(game, a.workshop_confirm(11, true), cx);
            assert!(a.rt.workshop_pending.is_none());
            assert!(a.rt.community.subscriptions.owner.is_none());
        });
    }

    #[gpui::test]
    fn subscribed_pages_commit_only_on_success_and_expire_on_account_switch(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let game = setup(a, cx, "workshop-following");
            a.scroll = 130.;
            a.community_action(game, Action::Subscriptions(2), cx);
            assert!(!a.rt.community.subscriptions.busy);
            a.community_action(game, Action::Subscriptions(1), cx);
            let first = a.rt.community.subscriptions.ticket;
            a.finish_subscriptions(game, first, Err(OFFLINE));
            let s = &a.rt.community.subscriptions;
            assert_eq!(
                (s.page, s.retry_page, s.error, a.scroll),
                (0, 1, Some(OFFLINE), 130.)
            );
            assert_eq!(s.batch.as_ref().unwrap().rows[0].id, 11);
            a.community_action(game, Action::Subscriptions(1), cx);
            let second = a.rt.community.subscriptions.ticket;
            a.finish_subscriptions(game, first, Ok(sample_workshop(90, 4, true)));
            assert!(a.rt.community.subscriptions.busy);
            a.finish_subscriptions(game, second, Ok(sample_workshop(22, 1, false)));
            assert_eq!((a.rt.community.subscriptions.page, a.scroll), (1, 0.));
            a.community_action(game, Action::Read(Entry::Workshop(11)), cx);
            assert!(a.page == P::Community(game));
            a.community_action(game, Action::Read(Entry::Workshop(22)), cx);
            let ticket = a.rt.community.doc.request;
            std::mem::swap(&mut a.rt.steam, &mut a.rt.accounts.steam[0]);
            a.rt.user = a.rt.steam.id.unwrap();
            a.rt.profile_key = a.rt.user;
            a.finish_subscription(game, 22, ticket, status(true), cx);
            assert!(a.page == P::Community(game));
            assert!(a.rt.community.doc.entry.is_none());
            assert!(a.rt.community.subscriptions.batch.is_none());
            a.community_action(game, Action::Subscriptions(0), cx);
            let ticket = a.rt.community.subscriptions.ticket;
            a.community_action(game, Action::Workshop(0, workshop::Sort::Popular), cx);
            a.finish_subscriptions(game, ticket, Ok(sample_workshop(33, 1, false)));
            assert!(!a.rt.community.subscriptions.active);
            assert!(a.rt.community.subscriptions.batch.is_none());
        });
    }

    #[gpui::test]
    fn unsubscribing_last_row_keeps_details_and_reloads_previous_page(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), std::time::Instant::now()));
        app.update(cx, |a, cx| {
            let game = setup(a, cx, "workshop-following");
            a.community_action(game, Action::Subscriptions(1), cx);
            let request = a.rt.community.subscriptions.ticket;
            a.finish_subscriptions(game, request, Ok(sample_workshop(22, 1, false)));
            a.community_action(game, Action::Read(Entry::Workshop(22)), cx);
            a.finish_subscription(game, 22, a.rt.community.doc.request, status(true), cx);
            a.community_action(game, Action::Change(22, false), cx);
            a.community_action(game, a.workshop_confirm(22, false), cx);
            let write = a.rt.workshop_pending.as_ref().unwrap().ticket;
            a.finish_subscription(game, 22, write, status(false), cx);
            assert_eq!(a.workshop_status(22), Subscription::Ready(false));
            let s = &a.rt.community.subscriptions;
            assert!(s.batch.as_ref().unwrap().rows.is_empty());
            assert!(s.busy && s.retry_page == 0);
            a.finish_subscriptions(game, s.ticket, Ok(sample_workshop(11, 3, false)));
            assert!(a.rt.community.workshop_item(22).is_some());
            a.go_back();
            assert!(a.page == P::Community(game));
            a.community_action(game, Action::Read(Entry::Workshop(22)), cx);
            assert!(a.page == P::Community(game));
        });
    }
}
