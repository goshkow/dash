//! Epic has no push feed here. Compare only verified, unfiltered head pages.
//! All three surfaces share a cursor so overlapping polls count a reply once.
use super::*;
use futures_util::{stream::FuturesUnordered, StreamExt};
use std::collections::VecDeque;
mod incoming;

pub(in crate::messenger) type Inboxes = HashMap<Peer, Inbox>;

#[derive(Default)]
pub(in crate::messenger) struct Inbox {
    session: Weak<EpicGames>,
    owner: String,
    account: String,
    // Only successful unfiltered reads from a surface extend this lease.
    opened: Option<Instant>,
    // Short, one-shot verification of a changed DM outside the open leases.
    discovered: Option<Instant>,
    checked: Option<Instant>,
    // Surface reads can complete out of order across desktop, TV and overlay.
    last_head: Option<Instant>,
    // A scheduling hint becomes usable only after verifying the same DM.
    activity: Option<String>,
    poll: Option<(Status, Option<String>)>,
    failures: u8,
    scope: (u64, u64),
    conversation: Option<String>,
    newest: u64,
    seen: VecDeque<String>,
    unread_ids: HashMap<String, u64>,
    unread: Option<Row>,
}

impl Inbox {
    // Slow round-robin polls still advance the unread count. Only the popup
    // and its preview expire after two minutes.
    fn alert_text(&self, now: u64) -> Option<&str> {
        let last = self.unread.as_ref()?;
        (now.saturating_sub(last.timestamp) <= 120).then_some(last.text.as_str())
    }

    fn same_session(&self, app: &Launcher) -> bool {
        self.owner == app.rt.egs.id
            && self.scope == (app.rt.profile_key, app.rt.egs.generation)
            && app
                .rt
                .egs
                .session
                .as_ref()
                .is_some_and(|s| self.session.ptr_eq(&Arc::downgrade(s)))
    }

    fn current(&self, app: &Launcher, peer: Peer) -> bool {
        self.same_session(app) && friend(app, peer) == Some(self.account.as_str())
    }

    // Keep counts from older pages, including rows pushed beyond this page's
    // boundary. A missing row inside the verified range has been withdrawn.
    fn older_unread(&self, page: &epic_chat::Page, total: usize) -> usize {
        let Some(first) = page.older.as_ref().and(page.rows.first()) else {
            return 0;
        };
        let displaced = self
            .unread_ids
            .iter()
            .filter(|&(id, time)| {
                *time <= first.timestamp && !page.rows.iter().any(|r| r.id == *id)
            })
            .count();
        total.saturating_sub(self.unread_ids.len() - displaced)
    }

    fn observe(&mut self, page: &epic_chat::Page, now: u64, baseline: bool) -> usize {
        let changed = self.conversation.is_some() && self.conversation != page.conversation;
        if changed {
            self.seen.clear();
            self.unread_ids.clear();
            self.newest = 0;
        }
        // A DM can be created after the user opened an empty conversation.
        // Its first incoming row is new only if it postdates the initial read.
        let initial = baseline || changed || self.newest == 0;
        if initial {
            self.newest = self.newest.max(now);
        }
        self.conversation.clone_from(&page.conversation);
        // Deleting the tail can leave an older, nonempty page. Keep only
        // unread IDs still present on this head, never withdrawn message text.
        self.unread_ids
            .retain(|id, _| page.rows.iter().any(|r| !r.sent && r.id == *id));
        let mut count = 0;
        let mut newest = self.newest;
        let overlap = page.rows.iter().rposition(|r| self.seen.contains(&r.id));
        for (index, row) in page.rows.iter().enumerate() {
            if self.seen.contains(&row.id) {
                continue;
            }
            self.seen.push_back(row.id.clone());
            newest = newest.max(row.timestamp.min(now));
            if initial
                || row.sent
                || overlap.is_some_and(|i| index <= i)
                || row.timestamp < self.newest
                || row.timestamp > now.saturating_add(5)
            {
                continue;
            }
            count += 1;
            self.unread_ids.insert(row.id.clone(), row.timestamp);
        }
        self.unread = page
            .rows
            .iter()
            .rev()
            .find(|row| self.unread_ids.contains_key(&row.id))
            .cloned();
        self.newest = newest;
        while self.seen.len() > PAGE_ROWS * 3 {
            self.seen.pop_front();
        }
        count
    }
}

impl History {
    /// Only verified, unfiltered head reads populate the inbox. Restore its
    /// single live row while rechecking access and fetching the current page.
    pub(crate) fn from_alert(app: &Launcher, peer: Peer, thread: &Thread) -> Option<Self> {
        if !app.rt.prefs.epic_chat_autoload()
            || peer.0 != Store::Epic
            || app.rt.messenger.unread(peer.0, peer.1) == 0
        {
            return None;
        }
        app.epic_alert_text(peer)?;
        let inbox = app.rt.messenger.epic_alerts.get(&peer)?;
        let mut history = Self {
            scope: Scope::Friend {
                profile: app.rt.profile_key,
                owner: app.rt.egs.id.clone(),
                account: friend(app, peer)?.to_owned(),
                session: inbox.session.clone(),
            },
            rows: Vec::new(),
            revision: 0,
            status: Status::Ready,
            refresh: Refresh {
                enabled: true,
                resume: true,
                ..Default::default()
            },
            pages: Pages {
                conversation: inbox.conversation.clone(),
                ..Default::default()
            },
        };
        history.replace_rows(thread, vec![inbox.unread.as_ref()?.clone()], false);
        Some(history)
    }
}

impl Launcher {
    // The Epic account can stay signed in across a change of DASH profile.
    // Never carry its old read cursor, unread counts or pending notifications
    // across that boundary, even when no messenger window is open.
    fn discard_stale_epic_inbox(&mut self, cx: &mut Cx) {
        if self
            .rt
            .messenger
            .epic_background
            .page
            .as_ref()
            .is_some_and(|p| !p.scope.current(self))
            || self
                .rt
                .messenger
                .epic_alerts
                .values()
                .next()
                .is_some_and(|b| !b.same_session(self))
        {
            self.rt.messenger.reset(Store::Epic);
            cx.notify();
        }
    }

    pub(in crate::messenger) fn epic_unread_preview(&self, peer: Peer) -> Option<&Row> {
        if peer.0 != Store::Epic
            || !self.rt.prefs.epic_chat_autoload()
            || self.rt.messenger.unread(peer.0, peer.1) == 0
        {
            return None;
        }
        let inbox = self.rt.messenger.epic_alerts.get(&peer)?;
        inbox.current(self, peer).then_some(())?;
        inbox.unread.as_ref()
    }

    pub(in crate::messenger) fn epic_poll_enabled(&self) -> bool {
        let prefs = &self.rt.prefs;
        !prefs.disable_chat_alerts || (prefs.overlay_messages && !prefs.disable_overlay)
    }

    pub(crate) fn epic_alert_text(&self, peer: Peer) -> Option<&str> {
        let inbox = self.rt.messenger.epic_alerts.get(&peer)?;
        if !inbox.current(self, peer) {
            return None;
        }
        inbox.alert_text(library::now())
    }

    fn epic_updates(
        &mut self,
        peer: Peer,
        load: Load,
        result: &Result<epic_chat::Page, &'static str>,
        cx: &mut Cx,
    ) {
        self.epic_response(peer, load, Instant::now(), result, cx);
    }

    pub(super) fn epic_response(
        &mut self,
        peer: Peer,
        load: Load,
        started: Instant,
        result: &Result<epic_chat::Page, &'static str>,
        cx: &mut Cx,
    ) {
        if result.as_ref().is_err_and(|e| epic_chat::retryable(e)) {
            return;
        }
        let Some(account) = friend(self, peer).map(str::to_owned) else {
            return;
        };
        self.discard_stale_epic_inbox(cx);
        let state = &mut self.rt.messenger;
        let Ok(page) = result else {
            state.epic_alerts.remove(&peer);
            state.alerts.retain(|p| *p != peer);
            if state.unread.remove(&peer).is_some() {
                cx.notify();
            }
            return;
        };
        if !matches!(load, Load::Manual | Load::Poll | Load::Background) {
            return;
        }
        let Some(api) = &self.rt.egs.session else {
            return;
        };
        state
            .epic_background
            .watch
            .get_or_insert_with(|| cx.observe_self(Self::discard_stale_epic_inbox));
        let inbox = state.epic_alerts.entry(peer).or_default();
        let scope = (self.rt.profile_key, self.rt.egs.generation);
        if inbox.scope != scope
            || !inbox.session.ptr_eq(&Arc::downgrade(api))
            || inbox.owner != self.rt.egs.id
            || inbox.account != account
        {
            state.unread.remove(&peer);
            state.alerts.retain(|p| *p != peer);
            *inbox = Inbox {
                account,
                owner: self.rt.egs.id.clone(),
                session: Arc::downgrade(api),
                scope,
                ..Default::default()
            };
        }
        if inbox.last_head.is_some_and(|last| started < last) {
            return;
        }
        inbox.last_head = Some(started);
        let now = library::now();
        // A manual reopen after the background lease expired is a fresh
        // baseline. Never ring for messages fetched from unattended history.
        let baseline = inbox.newest == 0
            || !(inbox.active(Instant::now())
                || load == Load::Background && inbox.discovering(Instant::now()));
        inbox.discovered = None;
        let previous = inbox.unread.take();
        let older = inbox.older_unread(page, state.unread.get(&peer).copied().unwrap_or_default());
        let count = inbox.observe(page, now, baseline);
        inbox.checked = Some(Instant::now());
        inbox.failures = 0;
        if load != Load::Background {
            state.epic_background.denied = None;
            inbox.poll = None;
            inbox.activity = None;
            inbox.opened = inbox.checked;
        }
        if inbox.unread.is_none() {
            state.alerts.retain(|p| *p != peer);
            if state.unread.remove(&peer).is_some() {
                cx.notify();
            }
        } else {
            let unread = state.unread.entry(peer).or_default();
            let total = older.saturating_add(inbox.unread_ids.len());
            if *unread != total || previous != inbox.unread {
                *unread = total;
                cx.notify();
            }
            if count > 0 && inbox.alert_text(now).is_some() {
                self.chat_incoming(peer, Instant::now(), cx);
            }
        }
        if load != Load::Background {
            self.start_epic_notifications(cx);
        }
    }
}

pub(super) fn read_visible<S: Surface>(chat: &mut S, cx: &mut Context<S>) {
    let Some((app, peer, _)) = chat.epic_target(cx) else {
        return;
    };
    let Some(inbox) = app.rt.messenger.epic_alerts.get(&peer) else {
        return;
    };
    if !inbox.current(app, peer) {
        return;
    }
    let Some(last) = inbox.unread.as_ref().map(|r| r.id.clone()) else {
        return;
    };
    let Some(parts) = chat.epic_parts() else {
        return;
    };
    // Neither the consent card, a stale surface, nor scrolling through old
    // messages constitutes reading the new message. Never send an Epic receipt.
    if !parts.thread.scroll.is_following_tail()
        || !parts.history.as_ref().is_some_and(|h| {
            h.refresh.enabled
                && !h.refresh.resume
                && h.ready()
                && h.rows.iter().rev().any(|r| r.id == last)
        })
    {
        return;
    }
    chat.epic_apply(cx, |app, cx| {
        let state = &mut app.rt.messenger;
        if let Some(inbox) = state.epic_alerts.get_mut(&peer) {
            inbox.unread = None;
            inbox.unread_ids.clear();
        }
        state.alerts.retain(|p| *p != peer);
        if state.unread.remove(&peer).is_some() {
            cx.notify();
        }
    });
}

const IDLE_LIMIT: Duration = Duration::from_secs(6 * 3600);
const MAX_FAILURES: u8 = 5;
const MAX_RECENT: usize = 8;
const INTERVAL: Duration = Duration::from_secs(20);
const MAX_IN_FLIGHT: usize = 2;
const TICK: Duration = Duration::from_secs(5);
// Edits, deletions and access changes need not move Epic's activity cursor.
const RECHECK: Duration = Duration::from_secs(60);
// A single 429 pauses reads for two minutes. Pending verified cursors may
// survive that wait, but only a fresh message can produce a popup.
const RETRY_LIMIT: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub(in crate::messenger) struct Background {
    timer: Option<Task<()>>,
    manual: bool,
    revision: u64,
    watch: Option<gpui::Subscription>,
    page: Option<incoming::Snapshot>,
    denied: Option<incoming::Scope>,
}

impl Inbox {
    fn active(&self, now: Instant) -> bool {
        self.opened
            .is_some_and(|at| now.saturating_duration_since(at) < IDLE_LIMIT)
            && self.failures < MAX_FAILURES
    }

    fn discovering(&self, now: Instant) -> bool {
        self.discovered
            .is_some_and(|at| now.saturating_duration_since(at) < RETRY_LIMIT)
            && self.failures < MAX_FAILURES
    }

    fn due(&self, now: Instant) -> bool {
        let delay = INTERVAL * (1 << self.failures.min(3));
        self.poll.is_none()
            && self
                .checked
                .is_some_and(|at| now.saturating_duration_since(at) >= delay)
    }

    fn needs_page(&self, activity: Option<&str>, now: Instant) -> bool {
        activity.is_none()
            || self.activity.as_deref() != activity
            || self.failures != 0
            || self
                .checked
                .is_none_or(|at| now.saturating_duration_since(at) >= RECHECK)
    }
}

fn watched_chats<'a>(
    chats: impl Iterator<Item = (&'a Peer, &'a Inbox)>,
) -> Vec<(&'a Peer, &'a Inbox)> {
    let mut recent: Vec<_> = chats.collect();
    recent.sort_unstable_by_key(|&(p, b)| (Reverse(b.opened), p.1));
    recent.truncate(MAX_RECENT);
    recent
}

fn due_chats<'a>(
    chats: impl Iterator<Item = (&'a Peer, &'a Inbox)>,
    now: Instant,
) -> Vec<(Peer, Instant)> {
    let mut recent = watched_chats(chats);
    recent.retain(|(_, b)| b.due(now));
    recent.sort_unstable_by_key(|&(p, b)| (b.checked, p.1));
    recent
        .into_iter()
        .filter_map(|(&p, b)| Some((p, b.checked?)))
        .collect()
}

impl Launcher {
    pub(super) fn epic_read_started(&mut self, peer: Peer) {
        if let Some(inbox) = self.rt.messenger.epic_alerts.get_mut(&peer) {
            // A visible read takes precedence over queued and running requests.
            inbox.discovered = None;
            inbox.poll = None;
            // Its start is not a successful verification of the old cursor.
            inbox.activity = None;
            inbox.checked = Some(Instant::now());
        }
    }

    // Pause immediately even if the global preference was toggled twice
    // during the same network call. Do not replay the disabled interval.
    pub(crate) fn sync_epic_notifications(&mut self, cx: &mut Cx) {
        self.discard_stale_epic_inbox(cx);
        let enabled = self.epic_poll_enabled();
        let automatic = self.rt.prefs.epic_chat_autoload();
        let state = &mut self.rt.messenger;
        let bg = &mut state.epic_background;
        // A probe started before disabling automatic reads must not become
        // the next baseline, even if the user re-enables it immediately.
        let manual = !automatic;
        if !enabled || bg.manual != manual {
            bg.revision = bg.revision.wrapping_add(1);
            bg.manual = manual;
        }
        if !enabled || !automatic {
            state.epic_background.page = None;
            state.epic_background.denied = None;
            for inbox in state.epic_alerts.values_mut() {
                if inbox.discovered.take().is_some() {
                    inbox.poll = None;
                }
            }
        }
        if !enabled {
            state.epic_background.timer = None;
            for inbox in state.epic_alerts.values_mut() {
                inbox.poll = None;
            }
        } else if state.epic_background.timer.is_none() {
            let since = library::now();
            for inbox in state.epic_alerts.values_mut() {
                inbox.newest = inbox.newest.max(since);
                inbox.checked = Some(Instant::now());
                inbox.activity = None;
            }
            self.start_epic_notifications(cx);
        }
    }

    fn recent_allowed(&self, peer: Peer, now: Instant) -> bool {
        self.epic_poll_enabled()
            && self
                .rt
                .messenger
                .epic_alerts
                .get(&peer)
                .is_some_and(|b| b.active(now) && b.current(self, peer))
    }

    fn epic_read_allowed(&self, peer: Peer, now: Instant) -> bool {
        self.recent_allowed(peer, now)
            || (self.discover_epic_chats()
                && self
                    .rt
                    .messenger
                    .epic_alerts
                    .get(&peer)
                    .is_some_and(|b| b.discovering(now) && b.current(self, peer)))
    }

    fn recent_epic_chats(&self, now: Instant) -> impl Iterator<Item = (&Peer, &Inbox)> {
        self.rt
            .messenger
            .epic_alerts
            .iter()
            .filter(move |&(&peer, _)| self.recent_allowed(peer, now))
    }

    fn epic_poll_queue(&self, now: Instant) -> Vec<(Peer, Instant)> {
        due_chats(self.recent_epic_chats(now), now)
    }

    #[cfg(test)]
    fn next_epic_poll(&self, now: Instant) -> Option<(Peer, Instant)> {
        self.epic_poll_queue(now).into_iter().next()
    }

    fn start_epic_poll(
        &mut self,
        peer: Peer,
        checked: Instant,
        activity: Option<String>,
    ) -> Option<tokio::task::JoinHandle<Result<epic_chat::Page, &'static str>>> {
        let now = Instant::now();
        if !self.epic_read_allowed(peer, now) {
            return None;
        }
        let inbox = self.rt.messenger.epic_alerts.get_mut(&peer)?;
        if inbox.checked != Some(checked)
            || !inbox.due(now)
            || !inbox.needs_page(activity.as_deref(), now)
        {
            return None;
        }
        let api = inbox.session.upgrade()?;
        let owner = inbox.owner.clone();
        let account = inbox.account.clone();
        let job = crate::accounts::service()?
            .spawn(async move { epic_chat::history(&api, &owner, &account, false, None).await });
        inbox.poll = Some((Status::Polling(job.abort_handle()), activity));
        Some(job)
    }

    fn start_epic_notifications(&mut self, cx: &mut Cx) {
        if cfg!(any(test, feature = "previews"))
            || self.rt.messenger.epic_background.timer.is_some()
            || !self.epic_poll_enabled()
            || (self.rt.messenger.epic_alerts.is_empty() && !self.discover_epic_chats())
        {
            return;
        }
        self.rt
            .messenger
            .epic_background
            .watch
            .get_or_insert_with(|| cx.observe_self(Self::discard_stale_epic_inbox));
        self.rt.messenger.epic_background.timer = Some(cx.spawn(async move |weak, cx| {
            let mut wait = TICK;
            loop {
                cx.background_executor().timer(wait).await;
                let Ok(Some((queue, probe))) = weak.update(cx, |app, _| {
                    let now = Instant::now();
                    let inboxes = &app.rt.messenger.epic_alerts;
                    let discover = app.discover_epic_chats();
                    if !app.epic_poll_enabled()
                        || (!discover && !inboxes.values().any(|b| b.active(now)))
                    {
                        app.rt.messenger.epic_background.timer = None;
                        return None;
                    }
                    let queue = app.epic_poll_queue(now);
                    // One metadata request for the entire account. Never poll
                    // each friend or download previews to find changed DMs.
                    let probe = if discover || queue.len() > 1 {
                        let owner = app.rt.egs.id.clone();
                        let scope = incoming::Scope::new(app)?;
                        let at = library::now();
                        app.rt
                            .egs
                            .session
                            .clone()
                            .zip(crate::accounts::service())
                            .map(|(api, runtime)| {
                                let job = runtime.spawn(async move {
                                    epic_chat::changed_heads(&api, &owner).await
                                });
                                (Status::Polling(job.abort_handle()), job, scope, at)
                            })
                    } else {
                        None
                    };
                    Some((queue, probe))
                }) else {
                    break;
                };
                if queue.is_empty() && probe.is_none() {
                    wait = TICK;
                    continue;
                }
                wait = INTERVAL;
                let mut work: Vec<_> = queue
                    .into_iter()
                    .map(|(peer, checked)| (peer, checked, None))
                    .collect();
                if let Some((_cancel, job, scope, at)) = probe {
                    match job.await.unwrap_or(Err(epic_chat::NETWORK)) {
                        Ok(heads) => {
                            let Ok(true) = weak.update(cx, |app, cx| {
                                if !scope.current(app) {
                                    return false;
                                }
                                for (peer, _, marker) in &mut work {
                                    if let Some(b) = app.rt.messenger.epic_alerts.get(peer) {
                                        *marker = heads
                                            .iter()
                                            .find(|h| {
                                                h.account == b.account
                                                    && Some(&h.conversation)
                                                        == b.conversation.as_ref()
                                            })
                                            .map(|h| h.activity.clone());
                                    }
                                }
                                let unread = app.rt.messenger.unread.len();
                                let changed =
                                    app.new_epic_activity(scope, heads, at, Instant::now());
                                if app.rt.messenger.unread.len() != unread {
                                    cx.notify();
                                }
                                work.extend(
                                    changed
                                        .into_iter()
                                        .take(MAX_RECENT)
                                        .map(|(p, stamp, id)| (p, stamp, Some(id))),
                                );
                                true
                            }) else {
                                continue;
                            };
                        }
                        Err(error) if epic_chat::access_denied(error) => {
                            let _ = weak.update(cx, |app, cx| {
                                if !scope.current(app) {
                                    return;
                                }
                                for (peer, checked, _) in work {
                                    app.finish_epic_poll(peer, checked, Err(error), cx);
                                }
                                // Never keep a preview from a revoked or filtered session.
                                app.rt.messenger.epic_background.page = None;
                                app.rt.messenger.epic_background.denied = Some(scope);
                                app.rt.messenger.epic_alerts.clear();
                                app.rt.messenger.alerts.retain(|p| p.0 != Store::Epic);
                                app.rt.messenger.unread.retain(|p, _| p.0 != Store::Epic);
                                cx.notify();
                            });
                            continue;
                        }
                        Err(error)
                            if epic_chat::rate_limited(error) || epic_chat::transient(error) =>
                        {
                            wait = if epic_chat::rate_limited(error) {
                                RECHECK * 2
                            } else {
                                INTERVAL * 2
                            };
                            continue;
                        }
                        // Missing or malformed hints grant no access. Each
                        // ordinary history request verifies it independently.
                        _ => {}
                    }
                }

                let mut remaining = work.into_iter();
                let mut running = FuturesUnordered::new();
                loop {
                    while wait == INTERVAL && running.len() < MAX_IN_FLIGHT {
                        let Some((peer, checked, marker)) = remaining.next() else {
                            break;
                        };
                        let Ok(Some(job)) =
                            weak.update(cx, |app, _| app.start_epic_poll(peer, checked, marker))
                        else {
                            continue;
                        };
                        running.push(async move { (peer, checked, job.await) });
                    }
                    let Some((peer, checked, result)) = running.next().await else {
                        break;
                    };
                    if result.as_ref().is_err_and(|e| e.is_cancelled()) {
                        continue;
                    }
                    let result = result.unwrap_or(Err(epic_chat::NETWORK));
                    if let Err(error) = &result {
                        if epic_chat::rate_limited(error) {
                            wait = RECHECK * 2;
                        } else if epic_chat::transient(error) {
                            wait = wait.max(INTERVAL * 2);
                        }
                    }
                    if weak
                        .update(cx, |app, cx| {
                            app.finish_epic_poll(peer, checked, result, cx);
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }
        }));
    }

    fn finish_epic_poll(
        &mut self,
        peer: Peer,
        checked: Instant,
        result: Result<epic_chat::Page, &'static str>,
        cx: &mut Cx,
    ) {
        let now = Instant::now();
        let allowed = self.epic_read_allowed(peer, now);
        let Some(inbox) = self
            .rt
            .messenger
            .epic_alerts
            .get_mut(&peer)
            .filter(|b| b.checked == Some(checked))
        else {
            return;
        };
        let marker = inbox.poll.take().and_then(|(_, marker)| marker);
        if !allowed {
            return;
        }
        if result
            .as_ref()
            .is_err_and(|e| epic_chat::transient(e) || epic_chat::rate_limited(e))
        {
            inbox.checked = Some(now);
            inbox.failures = inbox.failures.saturating_add(1);
            return;
        }
        if inbox.discovered.is_some()
            && result
                .as_ref()
                .is_ok_and(|page| page.conversation != inbox.conversation)
        {
            inbox.discovered = None;
            return;
        }
        inbox.activity = marker.filter(|_| {
            result
                .as_ref()
                .is_ok_and(|page| page.conversation == inbox.conversation)
        });
        self.epic_updates(peer, Load::Background, &result, cx);
        if let Some(window) = self.rt.messenger.window {
            let _ =
                window.update(cx, |me, _, cx| {
                    if me.selected == Some(peer) {
                        if let Some(h) = me.epic.as_mut().filter(|h| {
                            h.refresh.enabled && h.ready() && h.current(self, Some(peer))
                        }) {
                            h.receive(&me.thread, Load::Poll, result);
                            cx.notify();
                        }
                        return;
                    }
                    let Some(h) = me
                        .epic_recent
                        .get_mut(&peer)
                        .filter(|h| h.refresh.enabled && h.ready() && h.current(self, Some(peer)))
                    else {
                        return;
                    };
                    match result {
                        Ok(page) => h.update_recent(page, self.rt.prefs.epic_chat_autoload()),
                        Err(_) => {
                            me.epic_recent.remove(&peer);
                        }
                    }
                    cx.notify();
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::AppContext;

    fn page(room: &str, rows: &[(&str, u64, bool)]) -> epic_chat::Page {
        epic_chat::Page {
            conversation: Some(room.into()),
            rows: rows
                .iter()
                .map(|&(id, timestamp, sent)| Row {
                    id: id.into(),
                    timestamp,
                    sent,
                    text: format!("message {id}"),
                })
                .collect(),
            older: None,
        }
    }

    #[test]
    fn only_new_incoming_ids_after_the_head_count_across_surfaces() {
        let mut inbox = Inbox::default();
        let first = page("dm", &[("a", 900, false), ("b", 1000, false)]);
        assert_eq!(inbox.observe(&first, 1000, true), 0);
        let next = page(
            "dm",
            &[
                ("backfill", 1000, false),
                ("b", 1000, false),
                ("mine", 1000, true),
                ("c", 1000, false),
                ("d", 1000, false),
            ],
        );
        assert_eq!(inbox.observe(&next, 1001, false), 2);
        assert_eq!(inbox.unread.as_ref().unwrap().id, "d");
        assert_eq!(inbox.observe(&next, 1001, false), 0);
        assert_eq!(inbox.observe(&first, 1002, false), 0);
        assert_eq!(inbox.observe(&next, 1002, false), 0);
        assert_eq!(inbox.observe(&page("dm", &[]), 1003, false), 0);
        assert!(inbox.unread.is_none());
        assert_eq!(
            inbox.observe(&page("dm", &[("late", 1001, false)]), 1200, false),
            1
        );
        assert!(inbox.alert_text(1200).is_none());
        assert_eq!(
            inbox.observe(&page("other", &[("e", 1200, false)]), 1200, false),
            0
        );
        assert!(inbox.unread.is_none());
    }

    #[test]
    fn epic_pagination_keeps_displaced_unread_but_not_withdrawn_rows() {
        let mut inbox = Inbox::default();
        let start = page("dm", &[("old", 995, false)]);
        assert_eq!(inbox.observe(&start, 1000, true), 0);
        let replies = page("dm", &[("a", 1001, false), ("b", 1003, false)]);
        assert_eq!(inbox.observe(&replies, 1003, false), 2);
        let mut shifted = page("dm", &[("mine", 1002, true), ("c", 1004, false)]);
        shifted.older = Some(epic_chat::Cursor {
            conversation: "dm".into(),
            before: "mine".into(),
        });
        assert_eq!(inbox.older_unread(&shifted, 2), 1);
        assert_eq!(inbox.observe(&shifted, 1004, false), 1);
        assert_eq!(inbox.unread_ids.len(), 1);
        assert_eq!(inbox.older_unread(&shifted, 2), 1);
    }

    #[test]
    fn slow_rotation_counts_unread_once_without_a_stale_popup() {
        let mut inbox = Inbox::default();
        let first = page("dm", &[("a", 1000, false)]);
        assert_eq!(inbox.observe(&first, 1000, true), 0);
        let next_poll = 1000 + 7 * 20;
        let late = page("dm", &[("a", 1000, false), ("b", 1001, false)]);
        assert_eq!(inbox.observe(&late, next_poll, false), 1);
        assert_eq!(inbox.unread.as_ref().unwrap().id, "b");
        assert_eq!(inbox.alert_text(next_poll), None);
        assert_eq!(inbox.observe(&late, next_poll + 20, false), 0);
        let fresh = page("dm", &[("b", 1001, false), ("c", next_poll + 21, false)]);
        assert_eq!(inbox.observe(&fresh, next_poll + 25, false), 1);
        assert_eq!(inbox.alert_text(next_poll + 25), Some("message c"));
    }

    #[test]
    fn new_conversation_after_empty_read_discards_old_and_unsolicited_history() {
        let mut inbox = Inbox::default();
        assert_eq!(inbox.observe(&epic_chat::Page::default(), 1000, true), 0);
        let first = page("dm", &[("old", 999, false), ("hello", 1001, false)]);
        assert_eq!(inbox.observe(&first, 1001, false), 1);
        assert_eq!(inbox.unread.as_ref().unwrap().id, "hello");
        let reopened = page("dm", &[("silent", 1002, false)]);
        assert_eq!(inbox.observe(&reopened, 1002, true), 0);
        assert_eq!(inbox.observe(&reopened, 1003, false), 0);
        assert_eq!(Inbox::default().observe(&first, 1001, false), 0);
    }

    #[test]
    fn epic_queue_obeys_per_chat_backoff_and_expires_without_a_surface() {
        let start = Instant::now();
        let mut b = Inbox {
            opened: Some(start),
            checked: Some(start),
            ..Default::default()
        };
        assert!(!b.due(start + TICK));
        assert!(b.due(start + INTERVAL));
        assert!(b.active(start));
        assert!(!b.active(start + IDLE_LIMIT));
        b.failures = 3;
        assert!(!b.due(start + 7 * INTERVAL));
        assert!(b.due(start + 8 * INTERVAL));
        b.failures = MAX_FAILURES;
        assert!(!b.active(start));
    }

    #[test]
    fn one_round_covers_eight_recent_chats_without_promoting_older_or_busy_ones() {
        let start = Instant::now();
        let now = start + RECHECK;
        let mut chats: Inboxes = (1..=10)
            .map(|id| {
                let opened = start + Duration::from_secs(id);
                (
                    (Store::Epic, id),
                    Inbox {
                        opened: Some(opened),
                        checked: Some(opened),
                        ..Default::default()
                    },
                )
            })
            .collect();
        let queue = |chats: &Inboxes| {
            due_chats(chats.iter(), now)
                .into_iter()
                .map(|(p, _)| p.1)
                .collect::<Vec<_>>()
        };
        assert_eq!(queue(&chats), [3, 4, 5, 6, 7, 8, 9, 10]);
        chats.get_mut(&(Store::Epic, 3)).unwrap().checked = Some(now);
        chats.get_mut(&(Store::Epic, 8)).unwrap().failures = 3;
        chats.get_mut(&(Store::Epic, 9)).unwrap().poll = Some((Status::Ready, None));
        assert_eq!(queue(&chats), [4, 5, 6, 7, 10]);
        let monitored = watched_chats(chats.iter());
        // The ninth DM remains eligible for discovery, busy ones do not.
        assert!(!monitored.iter().any(|(peer, _)| peer.1 == 2));
        assert!(monitored.iter().any(|(peer, _)| peer.1 == 3));
    }

    #[test]
    fn only_a_recently_verified_unchanged_cursor_can_skip_a_history_read() {
        let start = Instant::now();
        let at = start + INTERVAL;
        let mut inbox = Inbox {
            checked: Some(start),
            ..Default::default()
        };
        assert!(inbox.needs_page(Some("first"), at));
        inbox.activity = Some("first".into());
        assert!(!inbox.needs_page(Some("first"), at));
        assert!(inbox.needs_page(Some("second"), at));
        assert!(inbox.needs_page(None, at));
        assert!(inbox.needs_page(Some("first"), start + RECHECK));
        inbox.failures = 1;
        assert!(inbox.needs_page(Some("first"), at));
    }

    #[gpui::test]
    fn profile_change_clears_epic_alerts_and_reopening_expired_history_is_silent(
        cx: &mut gpui::TestAppContext,
    ) {
        let (owner, roster) = crate::accounts::epic_social::Roster::preview();
        let peer = (Store::Epic, roster.contacts[0].id);
        let now = library::now();
        let app = cx.new(|cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            a.demo = false;
            a.rt.profile_key = library::epic_profile_key(&owner);
            a.rt.egs.id = owner;
            a.rt.egs.friends = true;
            a.rt.egs.session = Some(Arc::new(EpicGames::new()));
            a.rt.contacts = roster.contacts.clone();
            a.rt.egs.social = roster;
            a
        });
        app.update(cx, |a, cx| {
            a.epic_updates(peer, Load::Manual, &Ok(page("dm", &[])), cx);
            a.rt.messenger.epic_alerts.get_mut(&peer).unwrap().opened = None;
            let old = page("dm", &[("old", now + 1, false)]);
            a.epic_updates(peer, Load::Manual, &Ok(old), cx);
            assert_eq!(a.rt.messenger.total_unread(), 0);
            let live = || page("dm", &[("old", now + 1, false), ("fresh", now + 2, false)]);
            a.epic_updates(peer, Load::Poll, &Ok(live()), cx);
            a.epic_updates(peer, Load::Poll, &Ok(live()), cx);
            assert_eq!(a.rt.messenger.total_unread(), 1);
            assert_eq!(a.epic_unread_preview(peer).unwrap().id, "fresh");
            a.rt.prefs.manual_epic_chat = true;
            assert!(a.epic_unread_preview(peer).is_none());
            a.rt.messenger.incoming(Store::Steam, peer.1);
        });
        app.update(cx, |a, cx| {
            a.rt.profile_key ^= 1;
            cx.notify();
        });
        app.read_with(cx, |a, _| {
            assert!(a.rt.messenger.epic_alerts.is_empty());
            assert_eq!(a.rt.messenger.unread(Store::Epic, peer.1), 0);
            assert_eq!(a.rt.messenger.unread(Store::Steam, peer.1), 1);
            assert!(a.epic_alert_text(peer).is_none());
        });
    }

    fn epic_fixture(cx: &mut gpui::TestAppContext) -> (gpui::Entity<Launcher>, Peer) {
        let (owner, roster) = crate::accounts::epic_social::Roster::preview();
        let peer = (Store::Epic, roster.contacts[0].id);
        let app = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = false;
            app.rt.profile_key = library::epic_profile_key(&owner);
            app.rt.egs.id = owner;
            app.rt.egs.friends = true;
            app.rt.egs.session = Some(Arc::new(EpicGames::new()));
            app.rt.contacts = roster.contacts.clone();
            app.rt.egs.social = roster;
            app.rt.prefs.disable_chat_alerts = false;
            app.rt.prefs.overlay_messages = false;
            app
        });
        (app, peer)
    }

    #[gpui::test]
    fn withdrawn_epic_tail_falls_back_to_unread_only_and_ignores_late_heads(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, peer) = epic_fixture(cx);
        let now = library::now();
        let old = ("older", now - 60, false);
        let first = ("a", now + 1, false);
        let last = ("b", now + 1, false);
        app.update(cx, |a, cx| {
            a.epic_updates(peer, Load::Manual, &Ok(page("dm", &[old])), cx);
            let late = Instant::now() - Duration::from_secs(1);
            a.epic_updates(peer, Load::Poll, &Ok(page("dm", &[old, first, last])), cx);
            assert_eq!(a.rt.messenger.total_unread(), 2);
            assert_eq!(a.epic_alert_text(peer), Some("message b"));

            let mut edited = page("dm", &[old, first]);
            edited.older = Some(epic_chat::Cursor {
                conversation: "dm".into(),
                before: "older".into(),
            });
            edited.rows[1].text = "edited".into();
            a.epic_updates(peer, Load::Poll, &Ok(edited), cx);
            assert_eq!(a.rt.messenger.total_unread(), 1);
            assert_eq!(a.epic_alert_text(peer), Some("edited"));
            a.epic_response(peer, Load::Poll, late, &Ok(page("dm", &[old])), cx);
            assert_eq!(a.epic_alert_text(peer), Some("edited"));

            a.epic_updates(peer, Load::Poll, &Ok(page("dm", &[old])), cx);
            assert_eq!(a.rt.messenger.total_unread(), 0);
            assert!(a.epic_alert_text(peer).is_none());
            assert!(a.epic_unread_preview(peer).is_none());
        });
    }

    fn discover(
        a: &mut Launcher,
        peer: Peer,
        activity: &str,
        at: u64,
    ) -> Vec<(Peer, Instant, String)> {
        let head = epic_chat::Head {
            account: friend(a, peer).unwrap().to_owned(),
            conversation: "room".into(),
            activity: activity.to_owned(),
        };
        a.new_epic_activity(
            incoming::Scope::new(a).unwrap(),
            vec![head],
            at,
            Instant::now(),
        )
    }

    #[gpui::test]
    fn unopened_epic_dm_starts_silent_counts_only_new_verified_rows_and_deduplicates(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, peer) = epic_fixture(cx);
        let now = library::now();
        app.update(cx, |a, cx| {
            assert!(discover(a, peer, "old", now - 30).is_empty());
            assert!(discover(a, peer, "old", now - 20).is_empty());
            assert!(a.rt.messenger.epic_alerts.is_empty());
            let due = discover(a, peer, "reply", now);
            assert_eq!(due.len(), 1);
            let (_, stamp, _) = due[0];
            assert!(a.epic_read_allowed(peer, Instant::now()));
            let history = || {
                page(
                    "room",
                    &[
                        ("old", now - 90, false),
                        ("mine", now - 10, true),
                        ("reply", now, false),
                    ],
                )
            };
            a.finish_epic_poll(peer, stamp, Ok(history()), cx);
            assert_eq!(a.rt.messenger.total_unread(), 1);
            assert_eq!(a.epic_alert_text(peer), Some("message reply"));
            assert!(discover(a, peer, "reply", now).is_empty());
            assert!(a.next_epic_poll(Instant::now() + RECHECK).is_none());
            let (_, next, _) = discover(a, peer, "edit", now)[0];
            a.finish_epic_poll(peer, next, Ok(history()), cx);
            assert_eq!(a.rt.messenger.total_unread(), 1);
            assert!(a.rt.messenger.window.is_none());
        });
    }

    #[gpui::test]
    fn unopened_epic_dm_retries_a_rate_limit_without_reviving_old_popups(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, peer) = epic_fixture(cx);
        let now = library::now();
        app.update(cx, |a, cx| {
            assert!(discover(a, peer, "before", now - 170).is_empty());
            let (_, stamp, _) = discover(a, peer, "after", now - 150)[0];
            a.finish_epic_poll(peer, stamp, Err(epic_chat::RATE_LIMIT), cx);
            let waited = Duration::from_secs(150);
            let b = a.rt.messenger.epic_alerts.get_mut(&peer).unwrap();
            b.checked = Some(Instant::now() - waited);
            b.discovered = b.checked;
            let (_, retry, _) = discover(a, peer, "after", now)[0];
            a.finish_epic_poll(
                peer,
                retry,
                Ok(page("room", &[("reply", now - 145, false)])),
                cx,
            );
            assert_eq!(a.rt.messenger.total_unread(), 1);
            assert!(a.epic_alert_text(peer).is_none());
            assert!(discover(a, peer, "after", now).is_empty());

            let mut other = epic_chat::Head {
                account: friend(a, peer).unwrap().to_owned(),
                conversation: "changed".into(),
                activity: "new".into(),
            };
            let scope = incoming::Scope::new(a).unwrap();
            assert!(a
                .new_epic_activity(scope, vec![other.clone()], now, Instant::now())
                .is_empty());
            assert_eq!(a.rt.messenger.total_unread(), 0);
            let stale = incoming::Scope::new(a).unwrap();
            a.rt.prefs.manual_epic_chat = true;
            a.sync_epic_notifications(cx);
            a.rt.prefs.manual_epic_chat = false;
            a.sync_epic_notifications(cx);
            other.activity = "during-pause".into();
            assert!(!stale.current(a));
            assert!(a
                .new_epic_activity(stale, vec![other], now, Instant::now())
                .is_empty());
            assert!(a.rt.messenger.epic_background.page.is_none());
            assert!(discover(a, peer, "fresh", now).is_empty());
        });
    }

    #[gpui::test]
    fn unopened_epic_dm_rejects_replaced_room_stale_session_and_manual_only_mode(
        cx: &mut gpui::TestAppContext,
    ) {
        let (app, peer) = epic_fixture(cx);
        let now = library::now();
        app.update(cx, |a, cx| {
            let scope = || incoming::Scope::new(a).unwrap();
            let saved = scope();
            let outsider = epic_chat::Head {
                account: "b".repeat(32),
                conversation: "another".into(),
                activity: "new".into(),
            };
            assert!(discover(a, peer, "a", now - 10).is_empty());
            let (_, stamp, _) = discover(a, peer, "b", now)[0];
            a.finish_epic_poll(
                peer,
                stamp,
                Ok(page("mismatch", &[("reply", now, false)])),
                cx,
            );
            assert_eq!(a.rt.messenger.total_unread(), 0);
            let (_, next, _) = discover(a, peer, "c", now)[0];
            a.rt.prefs.manual_epic_chat = true;
            a.sync_epic_notifications(cx);
            a.finish_epic_poll(peer, next, Ok(page("room", &[("reply", now, false)])), cx);
            assert_eq!(a.rt.messenger.total_unread(), 0);
            assert!(!a.discover_epic_chats());
            a.rt.prefs.manual_epic_chat = false;
            assert!(discover(a, peer, "d", now).is_empty());
            assert!(a
                .new_epic_activity(
                    incoming::Scope::new(a).unwrap(),
                    vec![outsider],
                    now,
                    Instant::now()
                )
                .is_empty());
            a.rt.egs.session = Some(Arc::new(EpicGames::new()));
            assert!(!saved.current(a));
            assert!(discover(a, peer, "changed", now).is_empty());
            assert!(a.rt.messenger.window.is_none());
        });
    }

    #[gpui::test]
    fn launcher_checks_opted_in_epic_dms_without_a_chat_window(cx: &mut gpui::TestAppContext) {
        let api = Arc::new(EpicGames::new());
        let (owner, roster) = crate::accounts::epic_social::Roster::preview();
        let peer = (Store::Epic, roster.contacts[0].id);
        let profile = library::epic_profile_key(&owner);
        let app = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = false;
            app.rt.egs.id = owner;
            app.rt.egs.friends = true;
            app.rt.egs.session = Some(api.clone());
            app.rt.contacts = roster.contacts.clone();
            app.rt.egs.social = roster;
            app.rt.profile_key = profile;
            app.rt.prefs.disable_chat_alerts = false;
            app.rt.prefs.overlay_messages = false;
            app
        });
        let now = library::now();
        let empty = epic_chat::Page::default();
        let head = || page("dm", &[("previous", now - 2, false), ("reply", now, false)]);
        let due = |app: &Launcher| app.next_epic_poll(Instant::now() + INTERVAL);
        app.update(cx, |a, cx| {
            assert!(a.rt.messenger.window.is_none());
            assert!(due(a).is_none());
            a.epic_updates(peer, Load::Filtered, &Ok(head()), cx);
            assert!(due(a).is_none());
            a.epic_updates(peer, Load::Manual, &Ok(empty), cx);
            assert!(a.next_epic_poll(Instant::now()).is_none());
            let (selected, stamp) = due(a).unwrap();
            assert_eq!(selected, peer);
            a.finish_epic_poll(peer, stamp, Ok(head()), cx);
            assert_eq!(a.rt.messenger.total_unread(), 1);
            assert_eq!(a.epic_alert_text(peer), Some("message reply"));
            a.finish_epic_poll(peer, stamp, Ok(epic_chat::Page::default()), cx);
            assert_eq!(a.rt.messenger.total_unread(), 1);
            assert!(a.rt.messenger.window.is_none());
        });
        // A newly created window does not have a window-local recent entry.
        let chat = cx.new(|cx| Messenger::build(app.clone(), cx));
        chat.update(cx, |m, cx| {
            m.validate(app.read(cx));
            assert!(m.epic_recent.is_empty());
            assert_eq!(m.epic_roster_row(app.read(cx), peer).unwrap().id, "reply");
            assert_eq!(m.roster_activity(app.read(cx), peer), now);
            m.select(Some(peer), app.read(cx));
            assert_eq!(m.epic.as_ref().unwrap().rows[0].id, "reply");
            read_visible(m, cx);
            assert_eq!(app.read(cx).rt.messenger.total_unread(), 1);
        });
        app.update(cx, |a, cx| {
            let (_, stale) = due(a).unwrap();
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let job = rt.spawn(async {});
            a.rt.messenger.epic_alerts.get_mut(&peer).unwrap().poll =
                Some((Status::Polling(job.abort_handle()), Some("queued".into())));
            assert!(due(a).is_none());
            a.epic_read_started(peer);
            assert!(rt.block_on(job).is_err_and(|e| e.is_cancelled()));
            a.finish_epic_poll(peer, stale, Err(epic_chat::FILTERED), cx);
            a.epic_updates(peer, Load::Manual, &Ok(head()), cx);
            assert_eq!(a.rt.messenger.total_unread(), 1);
            let (_, checked) = due(a).unwrap();
            a.rt.messenger.epic_alerts.get_mut(&peer).unwrap().poll =
                Some((Status::Ready, Some("verified".into())));
            a.finish_epic_poll(peer, checked, Ok(head()), cx);
            assert_eq!(
                a.rt.messenger.epic_alerts[&peer].activity.as_deref(),
                Some("verified")
            );
            let (_, stale) = due(a).unwrap();
            a.rt.prefs.disable_chat_alerts = true;
            a.sync_epic_notifications(cx);
            assert!(due(a).is_none());
            a.rt.prefs.disable_chat_alerts = false;
            a.sync_epic_notifications(cx);
            a.finish_epic_poll(peer, stale, Err(epic_chat::FILTERED), cx);
            assert_eq!(a.rt.messenger.total_unread(), 1);
            let (_, stale) = due(a).unwrap();
            a.rt.egs.session = Some(Arc::new(EpicGames::new()));
            assert!(due(a).is_none());
            a.finish_epic_poll(peer, stale, Err(epic_chat::FILTERED), cx);
            assert!(a.epic_alert_text(peer).is_none());
            a.rt.egs.session = Some(api);
            a.rt.profile_key ^= 1;
            assert!(due(a).is_none());
            a.rt.profile_key = profile;
            assert!(a.next_epic_poll(Instant::now() + IDLE_LIMIT).is_none());
            let (_, checked) = due(a).unwrap();
            a.rt.messenger.epic_alerts.get_mut(&peer).unwrap().poll =
                Some((Status::Ready, Some("unverified".into())));
            a.finish_epic_poll(peer, checked, Err(epic_chat::NETWORK), cx);
            assert!(a.rt.messenger.epic_alerts[&peer].activity.is_none());
            assert!(due(a).is_none());
            let (_, checked) = a.next_epic_poll(Instant::now() + 2 * INTERVAL).unwrap();
            a.finish_epic_poll(peer, checked, Err(epic_chat::FILTERED), cx);
            assert!(due(a).is_none());
            assert_eq!(a.rt.messenger.total_unread(), 0);
            assert!(a.epic_alert_text(peer).is_none());
            assert!(!a.rt.messenger.epic_alerts.contains_key(&peer));
        });
    }

    #[gpui::test]
    fn epic_background_burst_replays_silently_until_read_at_the_tail(
        cx: &mut gpui::TestAppContext,
    ) {
        let api = Arc::new(EpicGames::new());
        let (owner, roster) = crate::accounts::epic_social::Roster::preview();
        let peer = (Store::Epic, roster.contacts[0].id);
        let account = roster.friend(peer.1).unwrap().account.clone();
        let profile = library::epic_profile_key(&owner);
        let launcher = cx.new(|cx| {
            let mut app = Launcher::new(cx.focus_handle(), Instant::now());
            app.demo = false;
            app.rt.egs.id = owner.clone();
            app.rt.egs.social = roster.clone();
            app.rt.egs.friends = true;
            app.rt.egs.session = Some(api.clone());
            app.rt.contacts = roster.contacts.clone();
            app.rt.profile_key = profile;
            app.rt.prefs.manual_epic_chat = true;
            app.rt.prefs.disable_chat_alerts = true;
            app.rt.prefs.overlay_messages = false;
            app
        });
        let chat = cx.new(|cx| Messenger::build(launcher.clone(), cx));
        let now = library::now();
        let first = || page("dm", &[("a", now, false)]);
        let burst = || {
            page(
                "dm",
                &[
                    ("a", now, false),
                    ("b", now + 1, false),
                    ("c", now + 1, false),
                ],
            )
        };
        launcher.update(cx, |a, cx| {
            a.epic_updates(peer, Load::Manual, &Ok(first()), cx);
            a.epic_updates(peer, Load::Earlier { filtered: false }, &Ok(burst()), cx);
            a.epic_updates(peer, Load::Filtered, &Ok(burst()), cx);
            assert_eq!(a.rt.messenger.total_unread(), 0);
            a.epic_updates(
                peer,
                Load::Poll,
                &Ok(page("dm", &[("a", now, false), ("b", now + 1, false)])),
                cx,
            );
            assert_eq!(a.rt.messenger.unread(peer.0, peer.1), 1);
            a.epic_updates(peer, Load::Poll, &Ok(burst()), cx);
            a.epic_updates(peer, Load::Poll, &Ok(burst()), cx);
            assert_eq!(a.rt.messenger.unread(peer.0, peer.1), 2);
            assert_eq!(a.epic_alert_text(peer), Some("message c"));
            assert_eq!(a.epic_alert_text((Store::Steam, peer.1)), None);
            let generation = a.rt.egs.generation;
            a.rt.egs.generation = generation.wrapping_add(1);
            assert!(History::from_alert(a, peer, &Thread::default()).is_none());
            a.rt.egs.generation = generation;
            // A fresh alert must respect manual history loading too.
            assert!(History::from_alert(a, peer, &Thread::default()).is_none());
            a.rt.prefs.manual_epic_chat = false;
            a.epic_updates(peer, Load::Poll, &Err(epic_chat::RATE_LIMIT), cx);
            assert_eq!(a.rt.messenger.total_unread(), 2);
            assert_eq!(a.epic_alert_text(peer), Some("message c"));

            a.rt.couch.active = true;
            a.popup = D::None;
            a.open_couch_chat(crate::couch::ChatTarget::new(a, 0), cx);
            let mut dialog = a.rt.couch.chat.take().unwrap();
            let h = dialog.epic.as_mut().unwrap();
            assert_eq!(h.rows[0].id, "c");
            assert!(h.refresh.resume);
            h.receive(&dialog.thread, Load::Manual, Err(epic_chat::FILTERED));
            assert!(h.needs_filter() && h.rows.is_empty() && !h.refresh.enabled);
            assert!(!h.refresh.resume);
            a.rt.couch.active = false;
        });
        chat.update(cx, |m, cx| {
            m.validate(launcher.read(cx));
            m.select(Some(peer), launcher.read(cx));
            read_visible(m, cx);
            assert_eq!(launcher.read(cx).rt.messenger.total_unread(), 2);
            let mut h = History {
                scope: Scope::Friend {
                    profile,
                    owner,
                    account,
                    session: Arc::downgrade(&api),
                },
                rows: Vec::new(),
                revision: 0,
                status: Status::Ready,
                refresh: Refresh::default(),
                pages: Pages::default(),
            };
            h.receive(&m.thread, Load::Manual, Ok(first()));
            m.epic = Some(h);
            read_visible(m, cx);
            assert_eq!(launcher.read(cx).rt.messenger.total_unread(), 2);
            m.select(None, launcher.read(cx));
            m.select(Some(peer), launcher.read(cx));
            let restored = m.epic.as_ref().unwrap();
            assert_eq!(restored.rows[0].id, "c");
            assert!(restored.refresh.resume && !m.epic_recent.contains_key(&peer));
            assert_eq!(m.thread.scroll.item_count(), 2);
            m.epic
                .as_mut()
                .unwrap()
                .receive(&m.thread, Load::Poll, Ok(burst()));
            assert!(!m.epic.as_ref().unwrap().refresh.resume);
            m.thread.scroll.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
            read_visible(m, cx);
            assert_eq!(launcher.read(cx).rt.messenger.total_unread(), 2);
            m.thread.to_end();
            read_visible(m, cx);
            assert_eq!(launcher.read(cx).rt.messenger.total_unread(), 0);
            assert!(launcher.read(cx).epic_alert_text(peer).is_none());
            launcher.update(cx, |a, _| a.rt.prefs.manual_epic_chat = true);
            m.select(None, launcher.read(cx));
            m.select(Some(peer), launcher.read(cx));
            assert!(m.epic.is_none());
            m.select(None, launcher.read(cx));
            assert!(!launcher.read(cx).recent_allowed(peer, Instant::now()));
            assert!(!m.epic_background(cx));
            launcher.update(cx, |a, _| {
                a.rt.prefs.overlay_messages = true;
                a.rt.prefs.disable_overlay = false;
            });
            assert!(m.epic_background(cx));
            assert!(launcher.read(cx).recent_allowed(peer, Instant::now()));
            launcher.update(cx, |a, _| a.rt.prefs.disable_overlay = true);
            assert!(!m.epic_background(cx));
            assert!(!launcher.read(cx).recent_allowed(peer, Instant::now()));
            launcher.update(cx, |a, _| a.rt.prefs.disable_chat_alerts = false);
            assert!(m.epic_background(cx));
            assert!(launcher.read(cx).recent_allowed(peer, Instant::now()));
            launcher.update(cx, |a, _| {
                a.rt.messenger.incoming(Store::Steam, peer.1);
                a.rt.messenger.incoming(Store::Epic, peer.1);
                a.replace_contacts(Store::Epic, a.rt.contacts.clone());
                assert_eq!(a.rt.messenger.unread(Store::Epic, peer.1), 1);
                a.replace_contacts(Store::Epic, vec![]);
                assert!(a.rt.messenger.epic_alerts.is_empty());
                assert_eq!(a.rt.messenger.unread(Store::Epic, peer.1), 0);
                assert_eq!(a.rt.messenger.unread(Store::Steam, peer.1), 1);
            });
            launcher.update(cx, |a, _| a.rt.messenger.reset(Store::Epic));
            assert!(!launcher.read(cx).recent_allowed(peer, Instant::now()));
        });
    }
}
